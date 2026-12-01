//! Access to the TPM device for a vault card's TPM method: checked on a worker thread and,
//! when the user lacks it, granted through a program of the system that asks for the
//! administrator's password (see `tpm_access`).
//!
//! Both run off the UI thread, since they read devices or wait for the user; their results
//! are posted back as tasks.

use super::*;
use crate::passwords::tpm_access::Way;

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
    /// One way runs: the system's dialog or the terminal is up.
    Granting(Way),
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
    /// The system's authentication dialog or the terminal is up.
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
            .is_some_and(|a| matches!(a.phase, AccessPhase::Granting(_)));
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

/// Asks the system to add the user to group `tss`, the best way first, or through a
/// terminal when `terminal`: the way runs on a worker thread, and a program of the
/// system asks for an administrator's password in its own window. The browser never
/// sees that password.
pub(super) fn grant_tpm_access(token: u32, terminal: bool) -> Result<(), String> {
    let (request, cancel) = with_shell(|s| {
        let card = s.passwords.card.as_mut().filter(|c| c.token == token)?;
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        let access = v.access.as_mut()?;
        let AccessReport::NotMember { requests, .. } = &access.report else {
            return None;
        };
        if access.phase != AccessPhase::Report {
            return None;
        }
        let request = if terminal {
            requests.iter().find(|r| r.way == Way::Terminal)?
        } else {
            requests.first()?
        }
        .clone();
        access.phase = AccessPhase::Granting(request.way);
        v.error = None;
        Some((request, access.cancel.clone()))
    })
    .ok_or("this card cannot ask for access now")?;
    send_card();
    let way = request.way;
    let spawned = std::thread::Builder::new()
        .name("tpm-grant".into())
        .spawn(move || {
            let outcome = tpm_access::grant(&request, &cancel);
            let mut task = GrantTask::new(token, way, outcome);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post the TPM access grant to the UI thread");
            }
        });
    if let Err(e) = spawned {
        granted(
            token,
            way,
            GrantOutcome::Failed(format!("cannot start: {e}")),
        );
    }
    Ok(())
}

wrap_task! {
    struct GrantTask {
        token: u32,
        way: Way,
        outcome: GrantOutcome,
    }

    impl Task {
        fn execute(&self) {
            granted(self.token, self.way, self.outcome.clone());
        }
    }
}

/// The grant of card `token`, asked `way`, ended. Only the way and the outcome are
/// logged, never the command's environment or output beyond the summary.
fn granted(token: u32, way: Way, outcome: GrantOutcome) {
    eprintln!("warning: TPM access through {way}: {outcome}");
    let message = match &outcome {
        // The group file changed: check again, which tells whether a new login is
        // needed (the card shows the running grant until then).
        GrantOutcome::Granted => return spawn_access_check(token),
        GrantOutcome::Dismissed | GrantOutcome::Canceled => "Canceled.".to_string(),
        GrantOutcome::NotAuthorized => {
            "The system did not allow it. An administrator can run the command instead.".into()
        }
        GrantOutcome::Unavailable(why) => {
            format!("{} could not ask: {why}.", capitalized(&way.to_string()))
        }
        GrantOutcome::Failed(why) => capitalized(why),
    };
    update_card_token(token, |v| {
        let Some(access) = v.access.as_mut() else {
            return;
        };
        access.phase = AccessPhase::Report;
        // A way that cannot ask at all gives its place to the next one.
        if let AccessReport::NotMember { requests, .. } = &mut access.report {
            *requests = tpm_access::remaining(requests, way, &outcome);
        }
        v.error = Some(message);
    });
}

/// Skips the way card `token` would use next, at the user's request (for example kdesu
/// asking for root's password where root has none).
pub(super) fn skip_tpm_way(token: u32) -> Result<(), String> {
    with_shell(|s| {
        let card = s.passwords.card.as_mut().filter(|c| c.token == token)?;
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        let access = v.access.as_mut()?;
        if access.phase != AccessPhase::Report {
            return None;
        }
        let AccessReport::NotMember { requests, .. } = &mut access.report else {
            return None;
        };
        // Only while another way follows.
        let way = requests.first().filter(|_| requests.len() > 1)?.way;
        *requests = tpm_access::without(requests, way);
        v.error = None;
        Some(())
    })
    .ok_or("there is no other way to ask")?;
    send_card();
    Ok(())
}

/// What the UI page draws for the access step.
pub(super) fn access_step(access: Option<&AccessCard>) -> UiStep<'_> {
    let Some(access) = access else {
        return UiStep::Failed;
    };
    let mut way = None;
    let mut helper = None;
    let mut terminal = false;
    let mut next = None;
    let (state, command, can_grant, note) = match &access.report {
        AccessReport::NotMember {
            requests,
            note,
            command,
        } => {
            // The way the grant button runs, or the one running.
            way = match access.phase {
                AccessPhase::Granting(running) => Some(running),
                _ => requests.first().map(|r| r.way),
            };
            helper = requests
                .iter()
                .find(|r| Some(r.way) == way)
                .and_then(|r| r.helper.as_deref())
                .and_then(|h| std::path::Path::new(h).file_name())
                .and_then(|n| n.to_str());
            terminal =
                way != Some(Way::Terminal) && requests.iter().any(|r| r.way == Way::Terminal);
            next = match access.phase {
                AccessPhase::Report => requests.get(1).map(|r| r.way),
                _ => None,
            };
            (
                match access.phase {
                    AccessPhase::Report => UiAccess::Missing,
                    AccessPhase::Granting(_) => UiAccess::Granting,
                    AccessPhase::Granted => UiAccess::Granted,
                },
                command.as_str(),
                !requests.is_empty(),
                note.as_deref(),
            )
        }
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
        way,
        helper,
        terminal,
        next,
        note,
    }
}
