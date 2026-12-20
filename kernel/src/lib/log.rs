//! Kernel logger (`klog` / `printk`) with severity levels and circular buffer.
//!
//! In M1 (single-CPU, interrupts disabled), mutual exclusion uses an atomic
//! flag. The full `IrqSpinLock` with `PerCpu::preempt_count` replaces this in
//! M3/M4.

use core::cell::UnsafeCell;
use core::fmt::{self, Write};
use core::mem::size_of;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::arch::serial;

/// Size of the circular kernel log buffer (64 KiB).
const RING_SIZE: usize = 64 * 1024;

/// Severity levels for kernel log records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum LogLevel {
    /// Fatal or unrecoverable errors.
    Error = 0,
    /// Unexpected conditions that the kernel can tolerate.
    Warn = 1,
    /// High-level boot and subsystem milestones.
    Info = 2,
    /// Detailed diagnostics.
    Debug = 3,
    /// Very verbose trace output (used by M2+ subsystems).
    #[allow(dead_code)]
    Trace = 4,
}

impl LogLevel {
    fn tag(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN ",
            Self::Info => "INFO ",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

struct RingBuffer {
    data: [u8; RING_SIZE],
    write_pos: usize,
    len: usize,
}

impl RingBuffer {
    const fn new() -> Self {
        Self {
            data: [0; RING_SIZE],
            write_pos: 0,
            len: 0,
        }
    }

    fn push_str(&mut self, s: &str) {
        for byte in s.bytes() {
            self.data[self.write_pos] = byte;
            self.write_pos = (self.write_pos + 1) % RING_SIZE;
            if self.len < RING_SIZE {
                self.len += 1;
            }
        }
    }
}

struct SyncLogState {
    lock: AtomicBool,
    buf: UnsafeCell<RingBuffer>,
}

// SAFETY: `buf` is only accessed while holding `lock` (acquired via CAS).
// Before M3/M4 interrupts are masked; panic paths use non-blocking `try_lock`.
unsafe impl Sync for SyncLogState {}

static LOG_LEVEL: AtomicU8 = AtomicU8::new(LogLevel::Info as u8);
static LOG_STATE: SyncLogState = SyncLogState {
    lock: AtomicBool::new(false),
    buf: UnsafeCell::new(RingBuffer::new()),
};

/// Initializes the logger with the requested maximum verbosity level.
pub fn init(level: LogLevel) {
    LOG_LEVEL.store(level as u8, Ordering::Release);
}

/// Returns how many bytes are currently stored in the circular log buffer.
pub fn buffered_len() -> usize {
    if LOG_STATE
        .lock
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return 0;
    }
    // SAFETY: `LOG_STATE.lock` is held exclusively by this execution context.
    let len = unsafe { (*LOG_STATE.buf.get()).len };
    LOG_STATE.lock.store(false, Ordering::Release);
    len
}

/// Returns the virtual range occupied by the circular log buffer storage.
pub fn ring_buffer_range() -> (u64, usize) {
    (
        core::ptr::addr_of!(LOG_STATE.buf) as u64,
        size_of::<RingBuffer>(),
    )
}

/// Logs a formatted record at `level` to both serial and the circular buffer.
pub fn log(level: LogLevel, args: fmt::Arguments<'_>) {
    if (level as u8) > LOG_LEVEL.load(Ordering::Acquire) {
        return;
    }

    let acquired = acquire_spin();
    let mut writer = LogWriter {
        store_in_ring: acquired,
    };
    let _ = write!(writer, "[{}][cpu0] ", level.tag());
    let _ = writer.write_fmt(args);
    let _ = writer.write_str("\n");

    if acquired {
        LOG_STATE.lock.store(false, Ordering::Release);
    }
}

/// Panic-safe logging path that never blocks waiting on the log lock.
pub fn panic_log(info: &PanicInfo<'_>) {
    let mut writer = serial::SerialWriter;
    let _ = writeln!(writer, "\n========================================");
    let _ = writeln!(writer, "[PANIC][cpu0] {}", info);
    let _ = writeln!(writer, "========================================");
}

fn acquire_spin() -> bool {
    for _ in 0..100_000 {
        if LOG_STATE
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

struct LogWriter {
    store_in_ring: bool,
}

impl Write for LogWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.store_in_ring {
            // SAFETY: `store_in_ring` is true only while `LOG_STATE.lock` is held.
            unsafe {
                (*LOG_STATE.buf.get()).push_str(s);
            }
        }
        serial::write_str(s);
        Ok(())
    }
}

/// Logs a formatted message at an explicit [`LogLevel`].
#[macro_export]
macro_rules! klog {
    ($level:expr, $($arg:tt)*) => {
        $crate::klib::log::log($level, core::format_args!($($arg)*))
    };
}

/// Logs an error message.
#[macro_export]
macro_rules! kerror {
    ($($arg:tt)*) => {
        $crate::klog!($crate::klib::log::LogLevel::Error, $($arg)*)
    };
}

/// Logs a warning message.
#[macro_export]
macro_rules! kwarn {
    ($($arg:tt)*) => {
        $crate::klog!($crate::klib::log::LogLevel::Warn, $($arg)*)
    };
}

/// Logs an informational message.
#[macro_export]
macro_rules! kinfo {
    ($($arg:tt)*) => {
        $crate::klog!($crate::klib::log::LogLevel::Info, $($arg)*)
    };
}

/// Logs a debug message.
#[macro_export]
macro_rules! kdebug {
    ($($arg:tt)*) => {
        $crate::klog!($crate::klib::log::LogLevel::Debug, $($arg)*)
    };
}
