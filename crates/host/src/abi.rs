//! The guest side of the host API that does not depend on the runtime
//! (`docs/plugins/host-api.md`, section 1): what `nl_send` and `nl_log` do with a
//! message once the runtime has copied it out of the guest's memory, the calls an
//! instance has outstanding, and the messages the host sends about the instance.
//!
//! A runtime ([`crate::wasm`] today; a JavaScript engine later) owns one [`Guest`] per
//! instance, hands it what the guest passes, and collects the encoded frames after each
//! invocation. Nothing here blocks or reads guest memory, so every rule is tested
//! without a runtime.

use ipc::codec::{self, Attachment, EncodeError};
use ipc::delivery::Delivery;
use ipc::limits::{MAX_LOG_TEXT, MAX_MESSAGE_BYTES, MAX_OUTSTANDING_CALLS, MAX_REQUEST_BODY_BYTES};
use ipc::messages::{HostMessage, LogLevel};
use ipc::request::{CallResult, ErrorCode, GuestCall, PluginRequest};
use ipc::text::Text;
use ipc::{CallId, InstanceId};
use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Log lines an instance may send per second (ipc, section 4.2); the rest are dropped.
pub const LOG_LINES_PER_SECOND: u32 = 50;
/// Bytes of a log line copied out of the guest: [`MAX_LOG_TEXT`] characters of at most
/// four bytes each. The line is cut at [`MAX_LOG_TEXT`] characters after decoding.
pub const MAX_LOG_BYTES: usize = MAX_LOG_TEXT * 4;
/// At most one `usage` per instance per this interval (ipc, section 4.2).
pub const USAGE_INTERVAL: Duration = Duration::from_secs(1);

/// What `nl_send` returns (host-api, section 1).
pub const SENT: i32 = 0;

/// `nl_wall_ms` at `now`: milliseconds since the Unix epoch, rounded down to the second
/// (host-api: coarse for timing attacks). A clock before 1970 reads as the epoch.
pub fn wall_ms(now: SystemTime) -> i64 {
    now.duration_since(UNIX_EPOCH).map_or(0, |d| {
        i64::try_from(d.as_secs()).unwrap_or(i64::MAX / 1000) * 1000
    })
}

/// `nl_random`: fills `buf` from the kernel. The system call itself, not glibc's
/// `getrandom`, which since glibc 2.41 first sets up a per-thread state for the vDSO with
/// `rt_sigprocmask` and `mmap`, calls the filter otherwise has no use for.
#[cfg(target_os = "linux")]
pub fn fill_random(buf: &mut [u8]) -> std::io::Result<()> {
    let mut filled = 0;
    while filled < buf.len() {
        let rest = &mut buf[filled..];
        // SAFETY: the pointer and length describe `rest`, which getrandom writes at most.
        let n = unsafe {
            libc::syscall(
                libc::SYS_getrandom,
                rest.as_mut_ptr(),
                rest.len(),
                0 as libc::c_uint,
            )
        };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        filled += n as usize;
    }
    Ok(())
}

fn code(code: ErrorCode) -> i32 {
    i32::from(code.code())
}

/// A call the guest made and the browser has not finished answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Outstanding {
    /// A `net_fetch` with `stream`: its `reply` is followed by `net_chunk`s, the last of
    /// which ends the call.
    streaming: bool,
    /// The `reply` of a streaming call arrived; chunks may follow.
    replied: bool,
}

/// One instance's bookkeeping, and the frames it has queued for the browser.
#[derive(Debug)]
pub struct Guest {
    instance: InstanceId,
    started: Instant,
    outstanding: BTreeMap<CallId, Outstanding>,
    log_window: Instant,
    logs_in_window: u32,
    last_usage: Option<Instant>,
    fuel_since_usage: u64,
    frames: Vec<u8>,
}

impl Guest {
    /// The bookkeeping of `instance`, created at `now` (the start of its clock).
    pub fn new(instance: InstanceId, now: Instant) -> Self {
        Self {
            instance,
            started: now,
            outstanding: BTreeMap::new(),
            log_window: now,
            logs_in_window: 0,
            last_usage: None,
            fuel_since_usage: 0,
            frames: Vec::new(),
        }
    }

    /// The instance this bookkeeping is for.
    pub fn instance(&self) -> InstanceId {
        self.instance
    }

    /// Milliseconds since the instance was created (`nl_monotonic_ms`).
    pub fn monotonic_ms(&self, now: Instant) -> i64 {
        i64::try_from(now.saturating_duration_since(self.started).as_millis()).unwrap_or(i64::MAX)
    }

    /// `nl_send` with the guest's JSON and the optional body, both already copied out of
    /// its memory: queues the request for the browser and returns 0, or refuses it with
    /// 400 (does not parse, a body the request cannot carry, a call id already
    /// outstanding), 413 (too large) or 429 (32 calls outstanding). A refused request
    /// never reaches the browser, so a guest cannot cause a protocol violation.
    pub fn send(&mut self, json: &[u8], body: Option<&[u8]>) -> i32 {
        if json.len() > MAX_MESSAGE_BYTES as usize
            || body.is_some_and(|b| b.len() > MAX_REQUEST_BODY_BYTES as usize)
        {
            return code(ErrorCode::TooLarge);
        }
        let Ok(GuestCall { call, request }) = serde_json::from_slice::<GuestCall>(json) else {
            return code(ErrorCode::Invalid);
        };
        let takes_body =
            matches!(&request, PluginRequest::NetFetch { method, .. } if method.has_body());
        if body.is_some() && !takes_body {
            return code(ErrorCode::Invalid);
        }
        if self.outstanding.len() >= MAX_OUTSTANDING_CALLS {
            return code(ErrorCode::RateLimited);
        }
        if self.outstanding.contains_key(&call) {
            return code(ErrorCode::Invalid);
        }
        let streaming = matches!(&request, PluginRequest::NetFetch { stream: true, .. });
        let message = HostMessage::Request {
            instance: self.instance,
            call,
            request,
            attachment: body.and_then(Attachment::of),
        };
        // Re-serialized, a request can be larger than the guest's JSON (ipc, section
        // 10.2): the size is checked on what is sent.
        match codec::encode(&message, body) {
            Ok(frames) => {
                self.frames.extend_from_slice(&frames);
                self.outstanding.insert(
                    call,
                    Outstanding {
                        streaming,
                        replied: false,
                    },
                );
                SENT
            }
            Err(EncodeError::TooLarge(_)) => code(ErrorCode::TooLarge),
            Err(_) => code(ErrorCode::Invalid),
        }
    }

    /// How many calls are outstanding.
    pub fn outstanding(&self) -> usize {
        self.outstanding.len()
    }

    /// Ends the calls a delivery answers, before the guest sees it. `Err` when the
    /// browser answers a call that is not outstanding (or a streaming call out of
    /// order): a protocol violation, since the browser keeps the same count.
    pub fn arrives(&mut self, delivery: &Delivery) -> Result<(), String> {
        match delivery {
            Delivery::Reply { call, result } => {
                let Some(entry) = self.outstanding.get_mut(call) else {
                    return Err(format!(
                        "reply to call {call} of instance {}, which is not outstanding",
                        self.instance
                    ));
                };
                if entry.replied {
                    return Err(format!(
                        "second reply to call {call} of instance {}",
                        self.instance
                    ));
                }
                if entry.streaming && matches!(result, CallResult::Ok(_)) {
                    entry.replied = true;
                } else {
                    self.outstanding.remove(call);
                }
                Ok(())
            }
            Delivery::NetChunk { call, done, .. } => {
                match self.outstanding.get(call) {
                    Some(Outstanding {
                        streaming: true,
                        replied: true,
                    }) => {}
                    _ => {
                        return Err(format!(
                            "chunk for call {call} of instance {}, which is not a streaming \
                             fetch that was answered",
                            self.instance
                        ));
                    }
                }
                if *done {
                    self.outstanding.remove(call);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// `nl_log` with the bytes copied out of the guest (at most [`MAX_LOG_BYTES`]).
    /// Levels 0 to 2 are debug, info and warn; anything else is an error line. Lines over
    /// [`LOG_LINES_PER_SECOND`] in a second are dropped.
    pub fn log(&mut self, level: i32, text: &[u8], now: Instant) {
        if now.saturating_duration_since(self.log_window) >= Duration::from_secs(1) {
            self.log_window = now;
            self.logs_in_window = 0;
        }
        if self.logs_in_window >= LOG_LINES_PER_SECOND {
            return;
        }
        self.logs_in_window += 1;
        let level = match level {
            0 => LogLevel::Debug,
            1 => LogLevel::Info,
            2 => LogLevel::Warn,
            _ => LogLevel::Error,
        };
        let text = Text::truncated(&String::from_utf8_lossy(text));
        self.push(&HostMessage::Log {
            instance: self.instance,
            level,
            text,
        });
    }

    /// Counts the fuel of an invocation and, at most once per [`USAGE_INTERVAL`], queues
    /// a `usage` with the fuel used since the last one.
    pub fn usage(&mut self, memory_bytes: u64, fuel_used: u64, now: Instant) {
        self.fuel_since_usage = self.fuel_since_usage.saturating_add(fuel_used);
        if self
            .last_usage
            .is_some_and(|last| now.saturating_duration_since(last) < USAGE_INTERVAL)
        {
            return;
        }
        self.last_usage = Some(now);
        let fuel_used = std::mem::take(&mut self.fuel_since_usage);
        self.push(&HostMessage::Usage {
            instance: self.instance,
            // Both fit in 53 bits: memory is at most 64 MiB, and fuel at 3 million units
            // per millisecond would take years to pass 2^53.
            memory_bytes: memory_bytes.min(ipc::json::MAX_SAFE_INTEGER),
            fuel_used: fuel_used.min(ipc::json::MAX_SAFE_INTEGER),
        });
    }

    /// Queues a message about the instance.
    pub fn push(&mut self, message: &HostMessage) {
        match codec::encode(message, None) {
            Ok(frames) => self.frames.extend_from_slice(&frames),
            // Every message the host builds about an instance fits and follows the rules;
            // a failure is a bug, shown rather than hidden.
            Err(e) => eprintln!(
                "error: cannot queue {} for instance {}: {e}",
                message.kind().name(),
                self.instance
            ),
        }
    }

    /// The frames queued since the last call, in order.
    pub fn take_frames(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipc::codec::Decoder;
    use ipc::request::{Error, Response};

    fn decode(frames: &[u8]) -> Vec<(HostMessage, Option<Vec<u8>>)> {
        let mut decoder = Decoder::<HostMessage>::new();
        let mut out = Vec::new();
        let mut offset = 0;
        while offset < frames.len() {
            let (used, decoded) = decoder.feed(&frames[offset..]).unwrap();
            offset += used;
            if let Some(d) = decoded {
                out.push((d.message, d.attachment));
            }
        }
        decoder.finish().unwrap();
        out
    }

    fn call(id: u32, request: &str) -> Vec<u8> {
        format!(r#"{{"call":{id},"request":{request}}}"#).into_bytes()
    }

    const CONFIG_GET: &str = r#"{"req":"config_get"}"#;

    fn fetch(method: &str, stream: bool) -> String {
        format!(
            r#"{{"req":"net_fetch","url":"https://api.example.org/v1","method":"{method}","headers":[],"stream":{stream}}}"#
        )
    }

    #[test]
    fn a_request_is_forwarded_as_the_guest_sent_it_with_the_instance() {
        let mut guest = Guest::new(7, Instant::now());
        assert_eq!(guest.send(&call(12, CONFIG_GET), None), SENT);
        let sent = decode(&guest.take_frames());
        assert_eq!(
            sent,
            vec![(
                HostMessage::Request {
                    instance: 7,
                    call: 12,
                    request: PluginRequest::ConfigGet {},
                    attachment: None
                },
                None
            )]
        );
        assert!(guest.take_frames().is_empty());
    }

    #[test]
    fn a_body_travels_as_the_attachment_of_requests_that_take_one() {
        let mut guest = Guest::new(1, Instant::now());
        let body = b"{\"q\":1}";
        assert_eq!(
            guest.send(&call(1, &fetch("POST", false)), Some(body)),
            SENT
        );
        let sent = decode(&guest.take_frames());
        assert_eq!(sent[0].1.as_deref(), Some(&body[..]));
        for refused in [fetch("GET", false), CONFIG_GET.to_string()] {
            assert_eq!(guest.send(&call(2, &refused), Some(body)), 400, "{refused}");
        }
        let too_large = vec![b'x'; MAX_REQUEST_BODY_BYTES as usize + 1];
        assert_eq!(
            guest.send(&call(3, &fetch("POST", false)), Some(&too_large)),
            413
        );
        assert!(guest.take_frames().is_empty());
    }

    #[test]
    fn messages_that_do_not_parse_are_refused_with_400_and_never_forwarded() {
        let mut guest = Guest::new(1, Instant::now());
        for bad in [
            &b""[..],
            b"not json",
            b"{\"call\":1}",
            b"{\"call\":1,\"request\":{\"req\":\"config_get\"},\"extra\":1}",
            b"{\"call\":-1,\"request\":{\"req\":\"config_get\"}}",
            b"{\"call\":1,\"request\":{\"req\":\"launch_missiles\"}}",
            b"{\"call\":1,\"call\":2,\"request\":{\"req\":\"config_get\"}}",
            b"{\"call\":1,\"request\":{\"req\":\"config_get\"}}\xff",
        ] {
            assert_eq!(
                guest.send(bad, None),
                400,
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        assert!(guest.take_frames().is_empty());
        assert_eq!(guest.outstanding(), 0);
    }

    #[test]
    fn a_message_over_the_frame_limit_is_refused_with_413() {
        let mut guest = Guest::new(1, Instant::now());
        let huge = vec![b' '; MAX_MESSAGE_BYTES as usize + 1];
        assert_eq!(guest.send(&huge, None), 413);
        // At the limit as the guest wrote it, and smaller once re-serialized.
        let mut padded = call(1, CONFIG_GET);
        padded.splice(
            1..1,
            std::iter::repeat_n(b' ', MAX_MESSAGE_BYTES as usize - padded.len()),
        );
        assert_eq!(padded.len(), MAX_MESSAGE_BYTES as usize);
        assert_eq!(guest.send(&padded, None), SENT);
        // Under the limit as the guest wrote it, over it once re-serialized: `1e2` is
        // written back as `100.0`.
        let numbers = vec!["1e2"; 62_000].join(",");
        let grows = call(
            2,
            &format!(r#"{{"req":"widget_render","widget":"clock","tree":[{numbers}]}}"#),
        );
        assert!(grows.len() <= MAX_MESSAGE_BYTES as usize);
        assert_eq!(guest.send(&grows, None), 413);
        assert_eq!(guest.outstanding(), 1);
    }

    #[test]
    fn the_33rd_outstanding_call_is_refused_until_a_reply_ends_one() {
        let mut guest = Guest::new(1, Instant::now());
        for id in 0..32 {
            assert_eq!(guest.send(&call(id, CONFIG_GET), None), SENT, "{id}");
        }
        assert_eq!(guest.send(&call(32, CONFIG_GET), None), 429);
        assert_eq!(decode(&guest.take_frames()).len(), 32);
        guest
            .arrives(&Delivery::Reply {
                call: 5,
                result: CallResult::Ok(Response::Done {}),
            })
            .unwrap();
        assert_eq!(guest.send(&call(32, CONFIG_GET), None), SENT);
        assert_eq!(guest.send(&call(33, CONFIG_GET), None), 429);
    }

    #[test]
    fn a_call_id_already_outstanding_is_refused() {
        let mut guest = Guest::new(1, Instant::now());
        assert_eq!(guest.send(&call(4, CONFIG_GET), None), SENT);
        assert_eq!(guest.send(&call(4, CONFIG_GET), None), 400);
        assert_eq!(decode(&guest.take_frames()).len(), 1);
    }

    fn reply(call: CallId, ok: bool) -> Delivery {
        Delivery::Reply {
            call,
            result: if ok {
                CallResult::Ok(Response::Done {})
            } else {
                CallResult::Err(Error {
                    code: ErrorCode::Denied,
                    detail: Text::truncated("no"),
                })
            },
        }
    }

    fn chunk(call: CallId, done: bool) -> Delivery {
        Delivery::NetChunk { call, seq: 0, done }
    }

    #[test]
    fn replies_to_calls_that_are_not_outstanding_are_violations() {
        let mut guest = Guest::new(1, Instant::now());
        assert!(guest.arrives(&reply(1, true)).is_err());
        assert_eq!(guest.send(&call(1, CONFIG_GET), None), SENT);
        guest.arrives(&reply(1, false)).unwrap();
        assert!(guest.arrives(&reply(1, true)).is_err());
        assert!(guest.arrives(&chunk(1, true)).is_err());
    }

    #[test]
    fn a_streaming_fetch_stays_outstanding_until_its_last_chunk() {
        let mut guest = Guest::new(1, Instant::now());
        assert_eq!(guest.send(&call(1, &fetch("GET", true)), None), SENT);
        // A chunk before the reply is out of order.
        assert!(guest.arrives(&chunk(1, false)).is_err());
        let mut guest = Guest::new(1, Instant::now());
        assert_eq!(guest.send(&call(1, &fetch("GET", true)), None), SENT);
        guest.arrives(&reply(1, true)).unwrap();
        assert_eq!(guest.outstanding(), 1);
        assert!(guest.arrives(&reply(1, true)).is_err());
        guest.arrives(&chunk(1, false)).unwrap();
        guest.arrives(&chunk(1, true)).unwrap();
        assert_eq!(guest.outstanding(), 0);
        assert!(guest.arrives(&chunk(1, false)).is_err());
        // A refused streaming fetch ends with its reply.
        assert_eq!(guest.send(&call(2, &fetch("GET", true)), None), SENT);
        guest.arrives(&reply(2, false)).unwrap();
        assert_eq!(guest.outstanding(), 0);
        // A plain fetch ends with its reply too.
        assert_eq!(guest.send(&call(3, &fetch("GET", false)), None), SENT);
        guest.arrives(&reply(3, true)).unwrap();
        assert_eq!(guest.outstanding(), 0);
    }

    #[test]
    fn log_lines_are_cut_rate_limited_and_levelled() {
        let start = Instant::now();
        let mut guest = Guest::new(3, start);
        let long = "é".repeat(MAX_LOG_TEXT + 10);
        guest.log(2, long.as_bytes(), start);
        guest.log(9, b"bad \xff byte", start);
        let sent = decode(&guest.take_frames());
        let HostMessage::Log { level, text, .. } = &sent[0].0 else {
            panic!("{sent:?}");
        };
        assert_eq!(*level, LogLevel::Warn);
        assert_eq!(text.chars().count(), MAX_LOG_TEXT);
        let HostMessage::Log { level, text, .. } = &sent[1].0 else {
            panic!("{sent:?}");
        };
        assert_eq!(*level, LogLevel::Error);
        assert_eq!(text.as_str(), "bad \u{fffd} byte");
        for _ in 0..100 {
            guest.log(1, b"x", start + Duration::from_millis(500));
        }
        assert_eq!(decode(&guest.take_frames()).len(), 48);
        guest.log(1, b"x", start + Duration::from_millis(1000));
        assert_eq!(decode(&guest.take_frames()).len(), 1);
    }

    #[test]
    fn usage_is_sent_at_most_once_per_second_with_the_fuel_since_the_last() {
        let start = Instant::now();
        let mut guest = Guest::new(3, start);
        guest.usage(65_536, 10, start);
        guest.usage(65_536, 20, start + Duration::from_millis(400));
        guest.usage(131_072, 30, start + Duration::from_millis(999));
        guest.usage(131_072, 40, start + Duration::from_millis(1000));
        let sent: Vec<_> = decode(&guest.take_frames())
            .into_iter()
            .map(|(m, _)| m)
            .collect();
        assert_eq!(
            sent,
            vec![
                HostMessage::Usage {
                    instance: 3,
                    memory_bytes: 65_536,
                    fuel_used: 10
                },
                HostMessage::Usage {
                    instance: 3,
                    memory_bytes: 131_072,
                    fuel_used: 90
                }
            ]
        );
    }
}
