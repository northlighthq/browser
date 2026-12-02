//! The plugin host's sandbox, checked against the kernel: every forbidden system call
//! kills the process, no file or socket can be opened, and each defence-in-depth layer
//! works on its own.
//!
//! The sandbox needs a single-threaded process (`unshare(CLONE_NEWUSER)` fails once a
//! second thread exists) and, once in place, cannot be left. So this test has its own
//! `main` (`harness = false`): run without `HOST_SANDBOX_PROBE`, it starts itself once
//! per check with that variable set, and the child enters the sandbox through the same
//! `host::sandbox` functions the `plugin-host` executable uses, then tries the forbidden
//! thing. The parent judges how the child ended.
//!
//! The filter's checks run once with each host's filter (`plugin-host`'s and
//! `plugin-host-js`'s, `HOST_SANDBOX_PROFILE`); the JavaScript one also runs a QuickJS
//! instance under it. The other layers do not depend on the host.
//!
//! A machine without unprivileged user namespaces or Landlock fails the checks that
//! need them, with a message saying so; nothing is skipped.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing check should stop at the failing line"
)]

use std::process::ExitCode;

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn main() -> ExitCode {
    // The host refuses to run anywhere else (`host::sandbox`), so there is no sandbox to
    // check; say so rather than report checks that did not run.
    println!(
        "the plugin host's sandbox exists only on Linux x86-64; nothing to check on {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    ExitCode::SUCCESS
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn main() -> ExitCode {
    linux::main()
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux {
    use host::sandbox::{self, Profile, filter};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, ExitCode, ExitStatus, Stdio};
    use std::time::{Duration, Instant};

    const PROBE: &str = "HOST_SANDBOX_PROBE";
    const PORT: &str = "HOST_SANDBOX_PORT";
    const ABSTRACT: &str = "HOST_SANDBOX_ABSTRACT";
    const PROFILE: &str = "HOST_SANDBOX_PROFILE";

    /// The filter this probe enters with.
    fn profile() -> Profile {
        match std::env::var(PROFILE).as_deref() {
            Ok("js") => Profile::JavaScript,
            _ => Profile::Wasm,
        }
    }

    pub fn main() -> ExitCode {
        match std::env::var(PROBE) {
            Ok(name) => {
                child(&name);
                // A probe that should have been killed and was not reaches this line.
                println!("survived");
                ExitCode::SUCCESS
            }
            Err(_) => parent(),
        }
    }

    // ---- the child: enter the sandbox, then try one thing ----

    fn errno() -> i32 {
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }

    /// Enters the whole sandbox as the host does, with one extra thread waiting for
    /// `go`, which then makes the call `on_thread` names. Like the host's workers, the
    /// thread has started and allocated (glibc gives it a malloc arena on its first
    /// allocation) before the filter is installed.
    fn enter_with_thread(on_thread: Option<libc::c_long>) {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (started, ready) = std::sync::mpsc::channel::<Vec<u8>>();
        let (layers, ()) = sandbox::enter_for(3, profile(), move || {
            std::thread::spawn(move || {
                let _ = started.send(vec![0; 64]);
                if wait.recv().is_ok()
                    && let Some(nr) = on_thread
                {
                    // SAFETY: a system call with zero arguments; the filter decides.
                    unsafe { libc::syscall(nr) };
                }
                // Parked for the rest of the process's life.
                let _ = wait.recv();
            });
            ready
                .recv()
                .map(drop)
                .map_err(|_| "thread gone".to_string())
        })
        .unwrap_or_else(|e| fail(&e));
        // Namespaces and Landlock are checked by their own probes; here only the filter
        // matters, and it is required.
        let _ = layers;
        // Never dropped: the thread stays parked instead of exiting.
        let go: &'static _ = Box::leak(Box::new(go));
        if on_thread.is_some() {
            go.send(()).unwrap_or_else(|_| fail("worker gone"));
            // Give the worker time to make its call; the filter kills the whole process.
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                std::hint::spin_loop();
            }
        }
    }

    fn fail(message: &str) -> ! {
        println!("failed: {message}");
        std::process::exit(2)
    }

    fn child(name: &str) {
        match name {
            "allowed" => {
                enter_with_thread(None);
                // What the host does all the time: memory, randomness, writing.
                let mut v = vec![0u8; 8 << 20];
                let mut random = [0u8; 16];
                // The system call, as `nl_random` makes it: glibc's wrapper first sets
                // up vDSO state with calls the filter refuses.
                // SAFETY: `random` is valid for 16 bytes.
                let n = unsafe {
                    libc::syscall(libc::SYS_getrandom, random.as_mut_ptr(), 16usize, 0u32)
                };
                v[0] = random[0];
                drop(v);
                println!("alive {n}");
                std::process::exit(0);
            }
            "quickjs" => quickjs(),
            "open_file" => {
                enter_with_thread(None);
                // SAFETY: a NUL-terminated path; the filter decides before the kernel opens.
                unsafe { libc::open(c"/etc/hostname".as_ptr(), libc::O_RDONLY) };
            }
            "create_file" => {
                enter_with_thread(None);
                // SAFETY: as above.
                unsafe {
                    libc::open(
                        c"/tmp/plugin-host-probe".as_ptr(),
                        libc::O_WRONLY | libc::O_CREAT,
                        0o600,
                    )
                };
            }
            "unix_socket" => {
                enter_with_thread(None);
                // SAFETY: plain system call with constants.
                unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
            }
            "inet_socket" => {
                enter_with_thread(None);
                // SAFETY: plain system call with constants.
                unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
            }
            "socket_pair" => {
                enter_with_thread(None);
                let mut fds = [0; 2];
                // SAFETY: `fds` holds two ints.
                unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) };
            }
            "spawn_thread" => {
                enter_with_thread(None);
                let _ = std::thread::Builder::new().spawn(|| {});
            }
            "fork" => {
                enter_with_thread(None);
                // SAFETY: if the filter wrongly allowed it, the child exits at once.
                if unsafe { libc::fork() } == 0 {
                    // SAFETY: async-signal-safe exit in the child.
                    unsafe { libc::_exit(0) };
                }
            }
            "exec" => {
                enter_with_thread(None);
                let argv = [c"/bin/true".as_ptr(), std::ptr::null()];
                // SAFETY: NUL-terminated path and a null-terminated argv.
                unsafe { libc::execv(c"/bin/true".as_ptr(), argv.as_ptr()) };
            }
            "clone3" => {
                enter_with_thread(None);
                // struct clone_args with only exit_signal set: a fork, if it were allowed.
                let mut args = [0u64; 11];
                args[4] = libc::SIGCHLD as u64;
                // SAFETY: `args` is a valid clone_args of the size passed.
                let rc = unsafe {
                    libc::syscall(
                        libc::SYS_clone3,
                        args.as_mut_ptr(),
                        std::mem::size_of_val(&args),
                    )
                };
                if rc == 0 {
                    // SAFETY: the wrongly created child leaves at once.
                    unsafe { libc::_exit(0) };
                }
                println!("clone3 {rc} {}", errno());
                std::process::exit(0);
            }
            "mmap_exec" => {
                enter_with_thread(None);
                // SAFETY: an anonymous mapping; the filter decides first.
                unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        4096,
                        libc::PROT_READ | libc::PROT_EXEC,
                        libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                        -1,
                        0,
                    )
                };
            }
            "mprotect_exec" | "pkey_mprotect_exec" | "mprotect_write" => {
                enter_with_thread(None);
                // The mapping without PROT_EXEC is allowed; changing its protection,
                // with or without PROT_EXEC, kills.
                // SAFETY: an anonymous read-write mapping of one page, then a change of
                // its protection; the page is never used.
                unsafe {
                    let page = libc::mmap(
                        std::ptr::null_mut(),
                        4096,
                        libc::PROT_READ | libc::PROT_WRITE,
                        libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                        -1,
                        0,
                    );
                    if page == libc::MAP_FAILED {
                        fail("mmap");
                    }
                    match name {
                        "mprotect_exec" => {
                            libc::mprotect(page, 4096, libc::PROT_READ | libc::PROT_EXEC);
                        }
                        "pkey_mprotect_exec" => {
                            libc::syscall(
                                libc::SYS_pkey_mprotect,
                                page,
                                4096,
                                libc::PROT_READ | libc::PROT_EXEC,
                                -1,
                            );
                        }
                        _ => {
                            libc::mprotect(page, 4096, libc::PROT_READ);
                        }
                    }
                }
            }
            "x32" => {
                enter_with_thread(None);
                // getpid through the x32 ABI.
                // SAFETY: a system call without arguments.
                unsafe { libc::syscall(libc::SYS_getpid | filter::X32_SYSCALL_BIT as i64) };
            }
            "i386" => {
                enter_with_thread(None);
                // getpid (20) through the i386 gate, which a 64-bit process can still use.
                // SAFETY: int 0x80 with eax = 20 only reads eax and writes eax.
                unsafe {
                    std::arch::asm!("int 0x80", inlateout("eax") 20 => _, options(nostack));
                }
            }
            "thread_forbidden_call" => {
                // The filter was installed with TSYNC by the main thread; the thread that
                // already existed makes the forbidden call.
                enter_with_thread(Some(libc::SYS_getpid));
            }
            "worker_heap" => {
                // A worker allocates and frees more than glibc's trim threshold (128 KiB)
                // in blocks under its mmap threshold, so glibc gives memory at the top of
                // the worker's heap back, as a worker does after an instance is dropped.
                let (go, wait) = std::sync::mpsc::channel::<()>();
                let (done, finished) = std::sync::mpsc::channel::<usize>();
                let (started, ready) = std::sync::mpsc::channel::<Vec<u8>>();
                let (_, ()) = sandbox::enter_for(3, profile(), move || {
                    std::thread::spawn(move || {
                        let _ = started.send(vec![0; 64]);
                        if wait.recv().is_ok() {
                            let blocks: Vec<Vec<u8>> =
                                (0..32).map(|i| vec![i as u8; 64 << 10]).collect();
                            let total = blocks.iter().map(Vec::len).sum();
                            drop(std::hint::black_box(blocks));
                            let _ = done.send(total);
                        }
                        let _ = wait.recv();
                    });
                    ready
                        .recv()
                        .map(drop)
                        .map_err(|_| "thread gone".to_string())
                })
                .unwrap_or_else(|e| fail(&e));
                let go: &'static _ = Box::leak(Box::new(go));
                go.send(()).unwrap_or_else(|_| fail("worker gone"));
                let total = finished
                    .recv()
                    .unwrap_or_else(|_| fail("worker gone without an answer"));
                println!("alive {total}");
                std::process::exit(0);
            }
            "sweep" => sweep(),
            "namespaces" => namespaces_alone(),
            "landlock" => landlock_alone(),
            "prepared" => prepared(),
            "network_control" => {
                // Without any sandbox the same connections succeed, so the refusals in
                // the other probes come from the sandbox.
                let tcp = tcp_connect();
                let unix = abstract_connect();
                println!("tcp {tcp} unix {unix}");
                std::process::exit(0);
            }
            other => fail(&format!("unknown probe {other}")),
        }
    }

    /// What the JavaScript host does under its filter, through the same runtime: a
    /// module compiled and loaded, a delivery that allocates, collects, reads the local
    /// time and randomness, and the instance freed.
    fn quickjs() {
        use host::scheduler::{Load, Runtime};
        use ipc::messages::HostLimits;
        // As `plugin-host-js` does: the runtime is made before the sandbox.
        let js = host::js::Js::new().unwrap_or_else(|e| fail(&e));
        enter_with_thread(None);
        js.init(
            &HostLimits {
                inbox: 4,
                workers: 1,
                max_instances: Some(1),
            },
            3_000_000,
        )
        .unwrap_or_else(|e| fail(&e));
        let source = r#"
            export function start() {}
            export function handle() {
                let kept = [];
                for (let i = 0; i < 64; i++) kept.push(new Array(2048).fill({ i }));
                kept = null;
                const big = new Uint8Array(1 << 20);
                const local = new Date(0).toString().length > 6;
                Promise.resolve().then(() => nl.log(1, `quickjs ok ${big.length} ${local} ${nl.random(8).length}`));
            }
        "#;
        let load = Load {
            module: source.as_bytes().to_vec(),
            memory_bytes: 16 << 20,
            // Five seconds at the hinted rate.
            fuel: 15_000_000_000,
            start: serde_json::from_str(
                r#"{"api":1,"granted":[],"config":{},"widgets":[],"theme":"light","reduced_motion":false,"locale":"en","reason":"event"}"#,
            )
            .unwrap_or_else(|e| fail(&e.to_string())),
        };
        let mut out = Vec::new();
        let mut instance = js
            .load(1, load, &mut out)
            .unwrap_or_else(|| fail(&format!("load failed: {}", String::from_utf8_lossy(&out))));
        let timer = serde_json::from_str(r#"{"d":"timer","timer":"tick"}"#)
            .unwrap_or_else(|e| fail(&e.to_string()));
        js.deliver(&mut instance, timer, None, &mut out)
            .unwrap_or_else(|e| fail(&e));
        drop(instance);
        let out = String::from_utf8_lossy(&out);
        println!("alive {}", out.contains("quickjs ok 1048576 true 8"));
        std::process::exit(0);
    }

    /// Every system call number the filter does not allow, each in its own forked
    /// process after the filter is installed: all must die of SIGSYS (and `clone3` fail
    /// with `ENOSYS`). Prints one line per number: `nr signal exit`.
    fn sweep() {
        let _prepared = sandbox::prepare(3).unwrap_or_else(|e| fail(&e));
        let calls = filter::allowed(profile());
        let program = filter::program_for(&calls);
        let allowed: Vec<i64> = calls.iter().map(|(nr, _)| *nr).collect();
        let mut out = String::new();
        for nr in 0..1024i64 {
            if allowed.contains(&nr) {
                continue;
            }
            // SAFETY: this process is single-threaded; the child only installs the
            // filter and makes one call, then exits.
            let pid = unsafe { libc::fork() };
            if pid == 0 {
                // SAFETY: a call that, if wrongly allowed and blocking, ends the child
                // after 5 s instead of hanging the test.
                unsafe { libc::alarm(5) };
                if filter::install(&program).is_err() {
                    // SAFETY: async-signal-safe exit.
                    unsafe { libc::_exit(3) };
                }
                // SAFETY: zero arguments; the filter decides before the kernel looks.
                let rc = unsafe { libc::syscall(nr, 0, 0, 0, 0, 0, 0) };
                let code = if nr == libc::SYS_clone3 && rc == -1 && errno() == libc::ENOSYS {
                    0
                } else {
                    1
                };
                // SAFETY: async-signal-safe exit, also in a wrongly forked grandchild.
                unsafe { libc::_exit(code) };
            }
            let mut status = 0;
            // SAFETY: waiting for our own child.
            unsafe { libc::waitpid(pid, &mut status, 0) };
            let signal = if libc::WIFSIGNALED(status) {
                libc::WTERMSIG(status)
            } else {
                0
            };
            let exit = if libc::WIFEXITED(status) {
                libc::WEXITSTATUS(status)
            } else {
                -1
            };
            out.push_str(&format!("{nr} {signal} {exit}\n"));
        }
        print!("{out}");
        std::process::exit(0);
    }

    fn tcp_connect() -> String {
        let port: u16 = std::env::var(PORT).unwrap().parse().unwrap();
        match std::net::TcpStream::connect(("127.0.0.1", port)) {
            Ok(_) => "connected".into(),
            Err(e) => format!("error{}", e.raw_os_error().unwrap_or(0)),
        }
    }

    fn abstract_connect() -> String {
        let name = std::env::var(ABSTRACT).unwrap();
        let addr = SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
        match std::os::unix::net::UnixStream::connect_addr(&addr) {
            Ok(_) => "connected".into(),
            Err(e) => format!("error{}", e.raw_os_error().unwrap_or(0)),
        }
    }

    fn open_hostname() -> String {
        match std::fs::File::open("/etc/hostname") {
            Ok(_) => "opened".into(),
            Err(e) => format!("error{}", e.raw_os_error().unwrap_or(0)),
        }
    }

    fn list_root() -> String {
        match std::fs::read_dir("/") {
            Ok(entries) => format!("entries{}", entries.count()),
            Err(e) => format!("error{}", e.raw_os_error().unwrap_or(0)),
        }
    }

    /// Namespaces and the empty root alone, without Landlock or the filter.
    fn namespaces_alone() {
        sandbox::no_new_privs().unwrap_or_else(|e| fail(&e));
        sandbox::namespaces().unwrap_or_else(|e| fail(&e));
        // SAFETY: getuid takes no arguments.
        let uid = unsafe { libc::getuid() };
        let caps = sandbox::capabilities().unwrap_or_else(|e| fail(&e));
        println!(
            "uid {uid} root {} hostname {} tcp {} unix {} caps {}",
            list_root(),
            open_hostname(),
            tcp_connect(),
            abstract_connect(),
            caps_summary(&caps)
        );
        std::process::exit(0);
    }

    /// Which capability sets hold anything: `none`, or the names of the sets that do.
    fn caps_summary(caps: &sandbox::Capabilities) -> String {
        let held: Vec<&str> = [
            ("effective", caps.effective),
            ("permitted", caps.permitted),
            ("inheritable", caps.inheritable),
            ("bounding", caps.bounding),
            ("ambient", caps.ambient),
        ]
        .into_iter()
        .filter(|(_, set)| *set != 0)
        .map(|(name, _)| name)
        .collect();
        if held.is_empty() {
            "none".into()
        } else {
            held.join(",")
        }
    }

    /// Landlock alone, without namespaces or the filter.
    fn landlock_alone() {
        sandbox::no_new_privs().unwrap_or_else(|e| fail(&e));
        let abi = sandbox::landlock().unwrap_or_else(|e| fail(&e));
        println!(
            "abi {abi} root {} hostname {} tcp {} unix {}",
            list_root(),
            open_hostname(),
            tcp_connect(),
            abstract_connect()
        );
        std::process::exit(0);
    }

    /// Steps 1 to 6 as the host takes them, before the filter.
    fn prepared() {
        let prepared = sandbox::prepare(3).unwrap_or_else(|e| fail(&e));
        if let Err(e) = &prepared.layers.namespaces {
            fail(&format!("namespaces: {e}"));
        }
        if let Err(e) = &prepared.layers.landlock {
            fail(&format!("landlock: {e}"));
        }
        // SAFETY: PR_GET_DUMPABLE takes no further arguments.
        let dumpable = unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) };
        let limit = |resource| {
            let mut l = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: `l` is valid for writing.
            unsafe { libc::getrlimit(resource, &mut l) };
            format!("{}/{}", l.rlim_cur, l.rlim_max)
        };
        // SAFETY: fcntl F_GETFD on a descriptor number only queries it.
        let open: Vec<i32> = (0..64)
            .filter(|fd| unsafe { libc::fcntl(*fd, libc::F_GETFD) } != -1)
            .collect();
        let caps = sandbox::capabilities().unwrap_or_else(|e| fail(&e));
        println!(
            "dumpable {dumpable} core {} nofile {} fsize {} fds {open:?} caps {}",
            limit(libc::RLIMIT_CORE),
            limit(libc::RLIMIT_NOFILE),
            limit(libc::RLIMIT_FSIZE),
            caps_summary(&caps)
        );
        std::process::exit(0);
    }

    // ---- the parent: start each probe, judge how it ended ----

    struct Run {
        status: ExitStatus,
        stdout: String,
        stderr: String,
    }

    struct Env {
        port: u16,
        abstract_name: String,
        // Kept open so connections from outside the sandbox succeed.
        _tcp: TcpListener,
        _unix: UnixListener,
    }

    fn start(env: &Env, name: &str, extra_fd: bool) -> Run {
        start_in(env, "wasm", name, extra_fd)
    }

    /// Starts the probe `name` with the filter of `profile` ("wasm" or "js").
    fn start_in(env: &Env, profile: &str, name: &str, extra_fd: bool) -> Run {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .env_clear()
            .env(PROBE, name)
            .env(PROFILE, profile)
            .env(PORT, env.port.to_string())
            .env(ABSTRACT, &env.abstract_name)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // An inherited descriptor that the sandbox must close (fd 5 in the child).
        let inherited = if extra_fd {
            Some(std::fs::File::open("/dev/null").unwrap())
        } else {
            None
        };
        if let Some(file) = &inherited {
            use std::os::fd::AsRawFd;
            let fd = file.as_raw_fd();
            use std::os::unix::process::CommandExt;
            // SAFETY: dup2 is async-signal-safe; it gives the child the descriptor as 5
            // without the close-on-exec flag.
            unsafe {
                command.pre_exec(move || {
                    if libc::dup2(fd, 5) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let mut child = command.spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                break child.wait().unwrap();
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut stdout = String::new();
        let mut stderr = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        Run {
            status,
            stdout,
            stderr,
        }
    }

    fn describe(run: &Run) -> String {
        format!(
            "status {:?} (signal {:?}), stdout {:?}, stderr {:?}",
            run.status.code(),
            run.status.signal(),
            run.stdout.trim(),
            run.stderr.trim()
        )
    }

    fn killed_by_filter(env: &Env, profile: &str, name: &str) -> Result<(), String> {
        let run = start_in(env, profile, name, false);
        if run.status.signal() == Some(libc::SIGSYS) {
            return Ok(());
        }
        Err(format!(
            "expected SIGSYS from the filter; {}",
            describe(&run)
        ))
    }

    fn exits_with(env: &Env, name: &str, expected: &str) -> Result<(), String> {
        exits_in(env, "wasm", name, expected)
    }

    fn exits_in(env: &Env, profile: &str, name: &str, expected: &str) -> Result<(), String> {
        let run = start_in(env, profile, name, false);
        if run.status.success() && run.stdout.trim() == expected {
            return Ok(());
        }
        Err(format!("expected {expected:?}; {}", describe(&run)))
    }

    /// x86-64's `__NR_uretprobe` and `__NR_uprobe`.
    const UPROBE_RET: i64 = 335;
    const UPROBE: i64 = 336;

    const EACCES: i32 = libc::EACCES;
    const ENOENT: i32 = libc::ENOENT;

    fn checks(env: &Env) -> Vec<(String, Result<(), String>)> {
        let mut results = Vec::new();
        let mut check = |name: &str, result: Result<(), String>| {
            results.push((name.to_string(), result));
        };
        check(
            "quickjs_runs_and_frees_an_instance_under_the_javascript_filter",
            exits_in(env, "js", "quickjs", "alive true"),
        );
        for (profile, suffix) in [("wasm", ""), ("js", "_with_the_javascript_filter")] {
            filter_checks(env, profile, &mut |name, result| {
                check(&format!("{name}{suffix}"), result)
            });
        }
        check("the_network_is_reachable_without_the_sandbox", {
            exits_with(env, "network_control", "tcp connected unix connected")
        });
        check(
            "namespaces_alone_leave_an_empty_root_and_no_network",
            namespaces_result(env),
        );
        check(
            "landlock_alone_refuses_files_and_sockets",
            landlock_result(env),
        );
        check(
            "the_prepared_host_is_non_dumpable_limited_and_holds_no_inherited_descriptor_or_capability",
            prepared_result(env),
        );
        results
    }

    /// The checks of the filter itself, with the filter of `profile`.
    fn filter_checks(env: &Env, profile: &str, check: &mut dyn FnMut(&str, Result<(), String>)) {
        check(
            "the_filter_allows_what_the_host_needs",
            exits_in(env, profile, "allowed", "alive 16"),
        );
        check(
            "a_worker_can_free_memory_under_the_filter",
            exits_in(
                env,
                profile,
                "worker_heap",
                &format!("alive {}", 32 * (64 << 10)),
            ),
        );
        for (name, probe) in [
            ("opening_a_file_kills_the_host", "open_file"),
            ("creating_a_file_kills_the_host", "create_file"),
            ("a_unix_socket_kills_the_host", "unix_socket"),
            ("an_internet_socket_kills_the_host", "inet_socket"),
            ("a_socket_pair_kills_the_host", "socket_pair"),
            ("starting_a_thread_kills_the_host", "spawn_thread"),
            ("forking_kills_the_host", "fork"),
            ("executing_a_program_kills_the_host", "exec"),
            ("executable_mmap_kills_the_host", "mmap_exec"),
            ("making_memory_executable_kills_the_host", "mprotect_exec"),
            (
                "changing_memory_protection_kills_the_host",
                "mprotect_write",
            ),
            (
                "making_memory_executable_with_a_key_kills_the_host",
                "pkey_mprotect_exec",
            ),
            ("an_x32_system_call_kills_the_host", "x32"),
            ("an_i386_system_call_kills_the_host", "i386"),
            (
                "a_thread_started_before_the_filter_is_covered_by_it",
                "thread_forbidden_call",
            ),
        ] {
            check(name, killed_by_filter(env, profile, probe));
        }
        check(
            "clone3_fails_with_enosys",
            exits_in(
                env,
                profile,
                "clone3",
                &format!("clone3 -1 {}", libc::ENOSYS),
            ),
        );
        check(
            "every_forbidden_system_call_kills_the_host",
            sweep_result(env, profile),
        );
    }

    fn sweep_result(env: &Env, profile: &str) -> Result<(), String> {
        let run = start_in(env, profile, "sweep", false);
        if !run.status.success() {
            return Err(describe(&run));
        }
        let mut seen = 0;
        let mut wrong = Vec::new();
        for line in run.stdout.lines() {
            let parts: Vec<i64> = line.split(' ').map(|p| p.parse().unwrap()).collect();
            let [nr, signal, exit] = parts[..] else {
                return Err(format!("bad line {line:?}"));
            };
            seen += 1;
            let ok = match nr {
                n if n == libc::SYS_clone3 => signal == 0 && exit == 0,
                // The kernel runs these two without asking seccomp (kernel/seccomp.c,
                // `seccomp_uprobe_exception`): only the uprobe trampolines the kernel
                // maps may call them. Called from anywhere else, uretprobe kills the
                // caller with SIGILL and uprobe fails.
                UPROBE_RET => signal == i64::from(libc::SIGILL),
                UPROBE => signal == 0 && exit == 1,
                _ => signal == i64::from(libc::SIGSYS),
            };
            if !ok {
                wrong.push(format!("{nr}: signal {signal} exit {exit}"));
            }
        }
        let profile = if profile == "js" {
            Profile::JavaScript
        } else {
            Profile::Wasm
        };
        let expected = 1024 - filter::allowed(profile).len();
        if seen != expected {
            return Err(format!("{seen} calls checked, expected {expected}"));
        }
        if !wrong.is_empty() {
            return Err(format!("not killed by the filter: {}", wrong.join(", ")));
        }
        Ok(())
    }

    fn namespaces_result(env: &Env) -> Result<(), String> {
        let run = start(env, "namespaces", false);
        if run.stdout.starts_with("failed: cannot create namespaces") {
            return Err(format!(
                "this machine does not allow unprivileged user namespaces, so the host \
                 runs with reduced isolation here: {}",
                run.stdout.trim()
            ));
        }
        // Root inside (mapped to the caller), an empty root directory, no
        // /etc/hostname, no route to 127.0.0.1 (the new network namespace's loopback
        // is down), and no abstract socket of the parent's network namespace. The new
        // namespace gives root every capability in it, which `prepared` shows dropped.
        let expected = format!(
            "uid 0 root entries0 hostname error{ENOENT} tcp error{} unix error{} caps \
             effective,permitted,bounding",
            libc::ENETUNREACH,
            libc::ECONNREFUSED
        );
        if run.status.success() && run.stdout.trim() == expected {
            return Ok(());
        }
        Err(format!("expected {expected:?}; {}", describe(&run)))
    }

    fn landlock_result(env: &Env) -> Result<(), String> {
        let run = start(env, "landlock", false);
        if run.stdout.starts_with("failed:") {
            return Err(format!(
                "Landlock is not available on this machine, so the host runs with reduced \
                 isolation here: {}",
                run.stdout.trim()
            ));
        }
        // The real root, but nothing in it can be read or listed, TCP connections are
        // refused (Landlock ABI 4 and later) and abstract sockets outside the domain
        // too (ABI 6 and later).
        let Some(abi) = run
            .stdout
            .strip_prefix("abi ")
            .and_then(|s| s.split(' ').next())
            .and_then(|s| s.parse::<i32>().ok())
        else {
            return Err(describe(&run));
        };
        if abi < 6 {
            return Err(format!(
                "Landlock ABI {abi} cannot refuse TCP and abstract sockets (needs 6); {}",
                describe(&run)
            ));
        }
        let expected = format!(
            "abi {abi} root error{EACCES} hostname error{EACCES} tcp error{EACCES} unix error{}",
            libc::EPERM
        );
        if run.status.success() && run.stdout.trim() == expected {
            return Ok(());
        }
        Err(format!("expected {expected:?}; {}", describe(&run)))
    }

    fn prepared_result(env: &Env) -> Result<(), String> {
        let run = start(env, "prepared", true);
        let expected = format!(
            "dumpable 0 core 0/0 nofile {0}/{0} fsize 0/0 fds [0, 1, 2] caps none",
            sandbox::MAX_FILES
        );
        if run.status.success() && run.stdout.trim() == expected {
            return Ok(());
        }
        Err(format!("expected {expected:?}; {}", describe(&run)))
    }

    fn parent() -> ExitCode {
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = tcp.local_addr().unwrap().port();
        let abstract_name = format!("plugin-host-sandbox-test-{}", std::process::id());
        let unix =
            UnixListener::bind_addr(&SocketAddr::from_abstract_name(&abstract_name).unwrap())
                .unwrap();
        let env = Env {
            port,
            abstract_name,
            _tcp: tcp,
            _unix: unix,
        };
        let results = checks(&env);
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "\nrunning {} sandbox checks", results.len());
        let mut failed = 0;
        for (name, result) in &results {
            match result {
                Ok(()) => {
                    let _ = writeln!(out, "test {name} ... ok");
                }
                Err(e) => {
                    failed += 1;
                    let _ = writeln!(out, "test {name} ... FAILED\n    {e}");
                }
            }
        }
        let _ = writeln!(
            out,
            "\nsandbox checks: {} passed; {failed} failed\n",
            results.len() - failed
        );
        if failed == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}
