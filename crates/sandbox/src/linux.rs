//! The sandbox of Linux, in two layers.
//!
//! Seccomp has the kernel check each system call against a list: a call
//! that is not on it fails with "operation not permitted". The list leaves
//! out every call that opens a file, makes a socket or starts a program.
//! Landlock then refuses files and network connections by what they are
//! instead of by which call asks for them, so that a call the list lets
//! through by mistake still reaches nothing. Kernels before 5.13, and those
//! built without Landlock, run with the first layer alone.

use std::collections::BTreeMap;
use std::io;

use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen as Width, SeccompCmpOp as Is, SeccompCondition,
    SeccompFilter, SeccompRule, apply_filter,
};

use super::Error;

/// Calls that are allowed whatever they are given.
const ALLOWED: &[i64] = &[
    // What is already open: the socket to the browser, and the logs.
    libc::SYS_read,
    libc::SYS_write,
    libc::SYS_readv,
    libc::SYS_writev,
    libc::SYS_recvfrom,
    libc::SYS_sendto,
    libc::SYS_shutdown,
    libc::SYS_close,
    libc::SYS_dup,
    libc::SYS_ppoll,
    // Memory, including the machine code apps are compiled to, which
    // Wasmtime keeps in files that exist in memory only.
    libc::SYS_brk,
    libc::SYS_mmap,
    libc::SYS_mprotect,
    libc::SYS_munmap,
    libc::SYS_mremap,
    libc::SYS_madvise,
    libc::SYS_membarrier,
    libc::SYS_memfd_create,
    libc::SYS_ftruncate,
    // Threads. Starting one is checked by `RESTRICTED`.
    libc::SYS_futex,
    libc::SYS_set_robust_list,
    libc::SYS_rseq,
    libc::SYS_sched_yield,
    libc::SYS_sched_getaffinity,
    libc::SYS_gettid,
    libc::SYS_getpid,
    libc::SYS_exit,
    libc::SYS_exit_group,
    // Signals of its own: Wasmtime turns a fault in an app into an error.
    libc::SYS_rt_sigaction,
    libc::SYS_rt_sigprocmask,
    libc::SYS_rt_sigreturn,
    libc::SYS_sigaltstack,
    libc::SYS_restart_syscall,
    // Time and chance.
    libc::SYS_clock_gettime,
    libc::SYS_clock_getres,
    libc::SYS_clock_nanosleep,
    libc::SYS_nanosleep,
    libc::SYS_getrandom,
    // Allowed here so that `CLONE3_IS_MISSING` decides its error.
    libc::SYS_clone3,
];

#[cfg(target_arch = "x86_64")]
const ALLOWED_HERE: &[i64] = &[libc::SYS_poll, libc::SYS_time, libc::SYS_gettimeofday];
#[cfg(not(target_arch = "x86_64"))]
const ALLOWED_HERE: &[i64] = &[];

/// Calls that are allowed only when an argument, counted from zero, has one
/// of these values.
fn restricted() -> Vec<(i64, u8, Is, Vec<u64>)> {
    let itself = u64::from(std::process::id());
    let thread = libc::CLONE_THREAD as u64;
    vec![
        // A new thread, never a new process.
        (libc::SYS_clone, 0, Is::MaskedEq(thread), vec![thread]),
        // A signal to itself, which is how a program aborts.
        (libc::SYS_tgkill, 0, Is::Eq, vec![itself]),
        // Nothing that would have signals sent to another process.
        (
            libc::SYS_fcntl,
            1,
            Is::Eq,
            [
                libc::F_DUPFD_CLOEXEC,
                libc::F_GETFD,
                libc::F_SETFD,
                libc::F_GETFL,
                libc::F_ADD_SEALS,
            ]
            .map(|command| command as u64)
            .to_vec(),
        ),
        // Names for threads and for memory.
        (
            libc::SYS_prctl,
            0,
            Is::Eq,
            vec![libc::PR_SET_NAME as u64, libc::PR_SET_VMA as u64],
        ),
        // Its own limits.
        (libc::SYS_prlimit64, 0, Is::Eq, vec![0, itself]),
    ]
}

fn refused(why: impl std::fmt::Display) -> Error {
    Error(why.to_string())
}

/// The list as a program for the kernel.
fn allow_list() -> Result<BpfProgram, Error> {
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = ALLOWED
        .iter()
        .chain(ALLOWED_HERE)
        .map(|call| (*call, Vec::new()))
        .collect();
    for (call, argument, is, values) in restricted() {
        let mut either = Vec::new();
        for value in values {
            let condition = SeccompCondition::new(argument, Width::Dword, is.clone(), value)
                .map_err(refused)?;
            either.push(SeccompRule::new(vec![condition]).map_err(refused)?);
        }
        rules.insert(call, either);
    }
    let not_permitted = SeccompAction::Errno(libc::EPERM as u32);
    program(rules, not_permitted, SeccompAction::Allow)
}

/// `clone3` takes what it is asked in memory, where a filter cannot read
/// it, so it cannot be held to threads alone. The C library starts a thread
/// with `clone` instead if the kernel says it has no `clone3`.
fn clone3_is_missing() -> Result<BpfProgram, Error> {
    let rules = BTreeMap::from([(libc::SYS_clone3, Vec::new())]);
    let missing = SeccompAction::Errno(libc::ENOSYS as u32);
    program(rules, SeccompAction::Allow, missing)
}

fn program(
    rules: BTreeMap<i64, Vec<SeccompRule>>,
    otherwise: SeccompAction,
    on_list: SeccompAction,
) -> Result<BpfProgram, Error> {
    let architecture = std::env::consts::ARCH.try_into().map_err(refused)?;
    let filter = SeccompFilter::new(rules, otherwise, on_list, architecture).map_err(refused)?;
    filter.try_into().map_err(refused)
}

/// Refuses every file and network connection that Landlock knows how to
/// refuse. What is open already stays usable.
fn enter_landlock() -> io::Result<()> {
    /// `struct landlock_ruleset_attr`: what is refused unless a rule allows
    /// it. No rule is added.
    #[repr(C)]
    #[derive(Default)]
    struct Ruleset {
        files: u64,
        network: u64,
        scoped: u64,
    }
    const ASK_VERSION: u32 = 1;

    let result = |status: libc::c_long| match status {
        -1 => Err(io::Error::last_os_error()),
        status => Ok(status),
    };
    // SAFETY: with this flag and no ruleset, the call only returns which
    // version of Landlock the kernel has.
    let asked = result(unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<Ruleset>(),
            0_usize,
            ASK_VERSION,
        )
    });
    let version = match asked {
        Ok(version) => version,
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENOSYS | libc::EOPNOTSUPP)) => {
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    // Each version of Landlock added rights to refuse.
    let (file_rights, size) = match version {
        ..=1 => (13, 8),
        2 => (14, 8),
        3 => (15, 8),
        4 => (15, 16),
        5 => (16, 16),
        _ => (16, 24),
    };
    let ruleset = Ruleset {
        files: (1 << file_rights) - 1,
        // To listen and to connect.
        network: if version >= 4 { 0b11 } else { 0 },
        // Sockets by name, and signals, that lead outside this sandbox.
        scoped: if version >= 6 { 0b11 } else { 0 },
    };
    // SAFETY: `ruleset` is at least `size` bytes long and is only read.
    let descriptor = result(unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &raw const ruleset,
            size as usize,
            0_u32,
        )
    })?;
    // SAFETY: the descriptor was made just above, and is closed once. Giving
    // up new privileges is what the kernel asks for before it lets a process
    // without any confine itself.
    unsafe {
        let confined = result(libc::c_long::from(libc::prctl(
            libc::PR_SET_NO_NEW_PRIVS,
            1,
            0,
            0,
            0,
        )))
        .and_then(|_| {
            result(libc::syscall(
                libc::SYS_landlock_restrict_self,
                descriptor,
                0_u32,
            ))
        });
        libc::close(descriptor as i32);
        confined.map(|_| ())
    }
}

pub fn enter() -> Result<(), Error> {
    let (allowed, clone3) = (allow_list()?, clone3_is_missing()?);
    enter_landlock().map_err(|error| Error(format!("Landlock: {error}")))?;
    // The list comes last: it refuses the call that installs a filter.
    apply_filter(&clone3).map_err(refused)?;
    apply_filter(&allowed).map_err(refused)
}

pub fn is_confined(process_id: u32) -> Option<bool> {
    let status = std::fs::read_to_string(format!("/proc/{process_id}/status")).ok()?;
    let mode = status
        .lines()
        .find_map(|line| line.strip_prefix("Seccomp:"))?;
    // 2 is a process held to a filter.
    Some(mode.trim() == "2")
}
