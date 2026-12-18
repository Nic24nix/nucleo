//! Early polled UART 16550 serial console (`COM1`, `0x3F8`).
//!
//! Available before the heap, VFS, or full driver registry exist so that boot
//! diagnostics and panics are always visible.

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

use super::port::{inb, outb};

const COM1: u16 = 0x3F8;

const REG_DATA: u16 = 0;
const REG_INT_ENABLE: u16 = 1;
const REG_FIFO_CTRL: u16 = 2;
const REG_LINE_CTRL: u16 = 3;
const REG_MODEM_CTRL: u16 = 4;
const REG_LINE_STATUS: u16 = 5;

const LSR_TX_EMPTY: u8 = 1 << 5;

static INITIALIZED: AtomicBool = AtomicBool::new(false);

/// Initializes `COM1` at 115200 baud, 8N1, FIFO enabled.
pub fn init() {
    // SAFETY: Standard PC UART 16550 initialization sequence on COM1 (0x3F8).
    unsafe {
        // Disable all UART interrupts during early polled mode.
        outb(COM1 + REG_INT_ENABLE, 0x00);
        // Enable DLAB to program divisor.
        outb(COM1 + REG_LINE_CTRL, 0x80);
        // Divisor 1 => 115200 baud (low byte, high byte).
        outb(COM1 + REG_DATA, 0x01);
        outb(COM1 + REG_INT_ENABLE, 0x00);
        // 8 data bits, no parity, 1 stop bit; clear DLAB.
        outb(COM1 + REG_LINE_CTRL, 0x03);
        // Enable FIFO, clear RX/TX FIFOs, 14-byte interrupt threshold.
        outb(COM1 + REG_FIFO_CTRL, 0xC7);
        // Enable IRQs (OUT2), RTS, DTR.
        outb(COM1 + REG_MODEM_CTRL, 0x0B);

        // Quick loopback sanity test.
        outb(COM1 + REG_MODEM_CTRL, 0x1E);
        outb(COM1 + REG_DATA, 0xAE);
        let _echo = inb(COM1 + REG_DATA);
        // Restore normal operation mode.
        outb(COM1 + REG_MODEM_CTRL, 0x0F);
    }

    INITIALIZED.store(true, Ordering::Release);
}

/// Writes a single byte to `COM1`, converting `\n` to `\r\n`.
pub fn write_byte(byte: u8) {
    if !INITIALIZED.load(Ordering::Acquire) {
        return;
    }
    if byte == b'\n' {
        write_raw_byte(b'\r');
    }
    write_raw_byte(byte);
}

/// Writes raw bytes to `COM1`.
pub fn write_str(s: &str) {
    for byte in s.bytes() {
        write_byte(byte);
    }
}

fn write_raw_byte(byte: u8) {
    // SAFETY: Polling COM1 line status register and writing transmit buffer.
    unsafe {
        let mut spins: usize = 0;
        while (inb(COM1 + REG_LINE_STATUS) & LSR_TX_EMPTY) == 0 {
            core::hint::spin_loop();
            spins += 1;
            if spins > 1_000_000 {
                // Avoid hanging forever if no UART is attached.
                return;
            }
        }
        outb(COM1 + REG_DATA, byte);
    }
}

/// Zero-sized `core::fmt::Write` handle for direct early serial output.
pub struct SerialWriter;

impl Write for SerialWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write_str(s);
        Ok(())
    }
}
