//! Access to the TPM device for a vault card's TPM method: checked on a worker thread and,
//! when the user lacks it, granted through polkit (see `tpm_access`).
//!
//! Both run off the UI thread, since they read devices or wait for the user; their results
//! are posted back as tasks.

use super::*;

/// A vault card's TPM access check and the grant it may run.
pub(super) struct AccessCard {
    pub(super) report: AccessReport,
    pub(super) phase: AccessPhase,
    /// Set to stop a running grant (the card closed).
    pub(super) cancel: Arc<AtomicBool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AccessPhase {
    /// The check's report, nothing asked yet.
    Report,
    /// pkexec runs: the system's dialog is up.
    Granting,
    /// The grant succeeded; a new login is needed.
    Granted,
}

/// Where the TPM access fix stands.
#[derive(Serialize, Clone, Copy)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub(super) enum UiAccess {
    /// The user is not in group `tss`.
    Missing,
    /// The system's authentication dialog is up.
    Granting,
    /// Added to the group; a new login is needed.
    Granted,
    /// In the group already, but not in this login session.
    Relogin,
    /// Joining the group would not help.
    Blocked,
}

/// Checks, on a worker thread, whether the TPM method of vault card `token` can open
/// the TPM device; the card waits meanwhile. When it can (or there is no TPM, which the
/// method reports itself), the operation starts; otherwise the card says what is
/// missing (`Step::Access`).
pub(super) fn check_tpm_access(token: u32) {
    update_card_token(token, |v| {
        v.method = Some(Method::Tpm);
        v.step = Step::Working;
        v.error = None;
    });
    spawn_access_check(token);
}

/// Runs the access check of card `token` on a worker thread; [`access_checked`] gets
/// the report on the UI thread.
fn spawn_access_check(token: u32) {
    let spawned = std::thread::Builder::new()
        .name("tpm-access".into())
        .spawn(move || {
            let mut task = AccessTask::new(token, tpm_access::check());
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post the TPM access check to the UI thread");
            }
        });
    if let Err(e) = spawned {
        update_card_token(token, |v| {
            v.step = Step::Failed;
            v.error = Some(format!("Cannot check access to the TPM: {e}."));
        });
    }
}

wrap_task! {
    struct AccessTask {
        token: u32,
        report: AccessReport,
    }

    impl Task {
        fn execute(&self) {
            access_checked(self.token, self.report.clone());
        }
    }
}

/// The access check of card `token` ended with `report`.
fn access_checked(token: u32, report: AccessReport) {
    // Only for the card that asked, while it still waits (not canceled or moved on).
    let waiting = with_shell(|s| {
        s.passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)
            .is_some_and(|c| {
                matches!(&c.kind, CardKind::Vault(v)
                    if v.op.is_none() && matches!(v.step, Step::Working | Step::Access))
            })
    });
    if !waiting {
        return;
    }
    if report == AccessReport::Proceed {
        update_card_token(token, |v| v.access = None);
        return start_vault_op(token, Some(Method::Tpm), None);
    }
    update_card_token(token, |v| {
        // After a grant the user is in the group file: that is the success to show.
        let granted = v
            .access
            .as_ref()
            .is_some_and(|a| a.phase == AccessPhase::Granting);
        let phase = if granted && report == AccessReport::Relogin {
            AccessPhase::Granted
        } else {
            AccessPhase::Report
        };
        if granted && matches!(report, AccessReport::NotMember { .. }) {
            v.error = Some(format!(
                "The system reported success, but you are still not listed in group {}.",
                tpm_access::GROUP
            ));
        }
        v.step = Step::Access;
        v.access = Some(AccessCard {
            report,
            phase,
            cancel: Arc::new(AtomicBool::new(false)),
        });
    });
}

/// Asks the system, through polkit, to add the user to group `tss`: pkexec runs on a
/// worker thread and the desktop's authentication agent asks for an administrator's
/// password in its own dialog. The browser never sees that password.
pub(super) fn grant_tpm_access(token: u32) -> Result<(), String> {
    let (argv, cancel) = with_shell(|s| {
        let card = s.passwords.card.as_mut().filter(|c| c.token == token)?;
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        let access = v.access.as_mut()?;
        let AccessReport::NotMember {
            grant: Ok(argv), ..
        } = &access.report
        else {
            return None;
        };
        if access.phase != AccessPhase::Report {
            return None;
        }
        access.phase = AccessPhase::Granting;
        v.error = None;
        Some((argv.clone(), access.cancel.clone()))
    })
    .ok_or("this card cannot ask for access now")?;
    send_card();
    let spawned = std::thread::Builder::new()
        .name("tpm-grant".into())
        .spawn(move || {
            let outcome = tpm_access::grant(&argv, &cancel);
            let mut task = GrantTask::new(token, outcome);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post the TPM access grant to the UI thread");
            }
        });
    if let Err(e) = spawned {
        granted(token, GrantOutcome::Failed(format!("cannot start: {e}")));
    }
    Ok(())
}

wrap_task! {
    struct GrantTask {
        token: u32,
        outcome: GrantOutcome,
    }

    impl Task {
        fn execute(&self) {
            granted(self.token, self.outcome.clone());
        }
    }
}

/// The grant of card `token` ended. Only the outcome is logged, never the command's
/// environment or output beyond the summary.
fn granted(token: u32, outcome: GrantOutcome) {
    eprintln!("warning: TPM access through polkit: {outcome}");
    let message = match &outcome {
        // The group file changed: check again, which tells whether a new login is
        // needed (the card shows the running grant until then).
        GrantOutcome::Granted => return spawn_access_check(token),
        GrantOutcome::Dismissed | GrantOutcome::Canceled => "Canceled.".to_string(),
        GrantOutcome::NotAuthorized => {
            "The system did not allow it. An administrator can run the command instead.".into()
        }
        GrantOutcome::NoAgent => {
            "No authentication dialog could be shown. Run the command in a terminal instead.".into()
        }
        GrantOutcome::Failed(why) => capitalized(why),
    };
    update_card_token(token, |v| {
        let Some(access) = v.access.as_mut() else {
            return;
        };
        access.phase = AccessPhase::Report;
        // Nothing can ask for the password: only the terminal command is left.
        if outcome == GrantOutcome::NoAgent
            && let AccessReport::NotMember { grant, .. } = &mut access.report
        {
            *grant = Err(outcome.to_string());
        }
        v.error = Some(message);
    });
}

/// What the UI page draws for the access step.
pub(super) fn access_step(access: Option<&AccessCard>) -> UiStep<'_> {
    let Some(access) = access else {
        return UiStep::Failed;
    };
    let (state, command, can_grant, note) = match &access.report {
        AccessReport::NotMember { grant, command } => (
            match access.phase {
                AccessPhase::Report => UiAccess::Missing,
                AccessPhase::Granting => UiAccess::Granting,
                AccessPhase::Granted => UiAccess::Granted,
            },
            command.as_str(),
            grant.is_ok(),
            grant.as_ref().err().map(String::as_str),
        ),
        AccessReport::Relogin => (
            if access.phase == AccessPhase::Granted {
                UiAccess::Granted
            } else {
                UiAccess::Relogin
            },
            "",
            false,
            None,
        ),
        AccessReport::Blocked(why) => (UiAccess::Blocked, "", false, Some(why.as_str())),
        AccessReport::Proceed => return UiStep::Failed,
    };
    UiStep::Access {
        state,
        command,
        can_grant,
        note,
    }
}
