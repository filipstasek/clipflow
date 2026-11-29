//! Processing priority.
//!
//! ClipFlow only ever *lowers* the priority of its own worker threads and
//! child processes (FFmpeg), and only when the user opts in. It never touches
//! other processes or system-wide settings.

use serde::{Deserialize, Serialize};
use std::process::Command;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProcessingPriority {
    /// OS default — nothing is changed.
    #[default]
    Normal,
    /// Below-normal priority so Premiere / Resolve win CPU contention.
    Low,
}

/// Apply to the calling (worker) thread.
pub fn apply_to_current_thread(p: ProcessingPriority) {
    if p == ProcessingPriority::Normal {
        return;
    }
    #[cfg(target_os = "linux")]
    unsafe {
        // On Linux, PRIO_PROCESS with a thread id affects only that thread.
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 10);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        // Background QoS-like behaviour: lower this thread's scheduling.
        libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, libc::PRIO_DARWIN_BG);
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// Configure a child process (e.g. FFmpeg) to start with the given priority.
pub fn apply_to_command(cmd: &mut Command, p: ProcessingPriority) {
    if p == ProcessingPriority::Normal {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
}
