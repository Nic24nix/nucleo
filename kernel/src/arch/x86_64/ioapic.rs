//! I/O APIC minimal init for M3.

use core::ptr;

use super::paging;
use crate::kinfo;

const REG_VER: u32 = 0x01;
const REG_REDTBL_BASE: u32 = 0x10;
const REDIR_MASKED: u32 = 1 << 16;

pub struct IoApic {
    base: *mut u32,
    pub version: u8,
    pub max_redir_entries: u8,
}

impl IoApic {
    pub fn init(phys: u64) -> Self {
        let base = paging::map_mmio(phys, 0x20) as *mut u32;
        let mut ioapic = Self {
            base,
            version: 0,
            max_redir_entries: 0,
        };
        let ver = ioapic.read(REG_VER);
        ioapic.version = (ver & 0xff) as u8;
        ioapic.max_redir_entries = ((ver >> 16) & 0xff) as u8;
        kinfo!(
            "M3: ioapic phys={:#018x} version={:#04x} max_redir={}",
            phys,
            ioapic.version,
            ioapic.max_redir_entries
        );
        ioapic
    }

    pub fn entries(&self) -> u8 {
        self.max_redir_entries.saturating_add(1)
    }

    fn read(&mut self, reg: u32) -> u32 {
        // SAFETY: `base` points to IOAPIC MMIO mapped UC by paging::map_mmio.
        // Register select/data window protocol: write reg index to offset 0,
        // read value from offset 0x10.
        unsafe {
            ptr::write_volatile(self.base, reg);
            ptr::read_volatile(self.base.byte_add(0x10))
        }
    }

    fn write(&mut self, reg: u32, value: u32) {
        // SAFETY: Same IOREGSEL/IOWIN MMIO protocol as read.
        unsafe {
            ptr::write_volatile(self.base, reg);
            ptr::write_volatile(self.base.byte_add(0x10), value);
        }
    }

    pub fn mask_all_and_count(&mut self) -> (u8, u8) {
        let entries = self.entries();
        let mut masked = 0u8;
        for i in 0..entries {
            let reg_low = REG_REDTBL_BASE + (i as u32) * 2;
            let low = self.read(reg_low);
            self.write(reg_low, low | REDIR_MASKED);
            let readback = self.read(reg_low);
            if readback & REDIR_MASKED != 0 {
                masked = masked.saturating_add(1);
            }
        }
        (entries, masked)
    }
}
