//! ACPI table discovery for M3.
//!
//! Maps ACPI tables through the kernel MMIO window, validates them with
//! `nucleo_mm::acpi` parsers, and logs the discovered addresses.

use core::slice;

use nucleo_mm::acpi::{self, Madt, Rsdp};

use super::paging;
use crate::{kinfo, kwarn};

const SDT_HEADER_SIZE: usize = 36;
const RSDP_MAP_SIZE: usize = 36;

fn map_bytes(phys: u64, len: usize) -> &'static [u8] {
    let ptr = paging::map_mmio(phys, len) as *const u8;
    // SAFETY: `map_mmio` mapped `phys..phys+len` into the active kernel PML4 as
    // readable UC, NX memory. ACPI tables are firmware-provided memory and are
    // treated as immutable for the kernel lifetime. No mutable aliases exist.
    unsafe { slice::from_raw_parts(ptr, len) }
}

fn read_rsdp(rsdp_phys: u64) -> Rsdp {
    let bytes = map_bytes(rsdp_phys, RSDP_MAP_SIZE);
    let mut buf = [0u8; RSDP_MAP_SIZE];
    buf.copy_from_slice(bytes);
    acpi::parse_rsdp(&buf)
        .unwrap_or_else(|e| panic!("M3: invalid RSDP at {rsdp_phys:#018x}: {e:?}"))
}

fn map_sdt(phys: u64, expected: Option<&[u8; 4]>) -> &'static [u8] {
    let header_bytes = map_bytes(phys, SDT_HEADER_SIZE);
    let mut header_buf = [0u8; SDT_HEADER_SIZE];
    header_buf.copy_from_slice(header_bytes);
    let header = acpi::parse_sdt_header(&header_buf)
        .unwrap_or_else(|e| panic!("M3: ACPI SDT header parse failed at {phys:#018x}: {e:?}"));
    let len = header.length as usize;
    let table = map_bytes(phys, len);
    if let Some(sig) = expected {
        acpi::validate_sdt(table, sig).unwrap_or_else(|e| {
            let sig_name = core::str::from_utf8(sig).unwrap_or("????");
            panic!("M3: ACPI SDT {sig_name} invalid at {phys:#018x}: {e:?}")
        });
    } else {
        let hdr = acpi::parse_sdt_header(table)
            .unwrap_or_else(|e| panic!("M3: ACPI SDT invalid at {phys:#018x}: {e:?}"));
        let total = hdr.length as usize;
        let sum = table[..total]
            .iter()
            .fold(0u8, |acc, b| acc.wrapping_add(*b));
        if sum != 0 {
            panic!("M3: ACPI SDT checksum invalid at {phys:#018x}");
        }
    }
    table
}

fn parse_root(rsdp: Rsdp) -> (&'static str, u64) {
    if let Some(xsdt) = rsdp.xsdt_address {
        return ("XSDT", xsdt);
    }
    ("RSDT", rsdp.rsdt_address as u64)
}

/// Discovered ACPI information.
#[allow(dead_code)]
pub struct AcpiInfo {
    /// RSDP physical address.
    pub rsdp_phys: u64,
    /// Root table mode.
    pub mode: &'static str,
    /// MADT physical address.
    pub madt_phys: u64,
    /// HPET physical address, if present.
    pub hpet_phys: Option<u64>,
    /// Parsed MADT.
    pub madt: Madt,
    /// Parsed HPET.
    pub hpet: Option<nucleo_mm::acpi::Hpet>,
}

/// Discovers ACPI tables from the RSDP physical address.
pub fn init(rsdp_phys: u64) -> AcpiInfo {
    let rsdp = read_rsdp(rsdp_phys);
    let (mode, root_phys) = parse_root(rsdp);

    let root = if mode == "XSDT" {
        map_sdt(root_phys, Some(b"XSDT"))
    } else {
        map_sdt(root_phys, Some(b"RSDT"))
    };

    let mut madt_phys: Option<u64> = None;
    let mut hpet_phys: Option<u64> = None;

    if mode == "XSDT" {
        for addr in acpi::parse_xsdt_entries(root)
            .unwrap_or_else(|e| panic!("M3: invalid XSDT at {root_phys:#018x}: {e:?}"))
        {
            let hdr_bytes = map_sdt(addr, None);
            let hdr = acpi::parse_sdt_header(hdr_bytes)
                .unwrap_or_else(|e| panic!("M3: invalid SDT at {addr:#018x}: {e:?}"));
            match &hdr.signature {
                b"APIC" if madt_phys.is_none() => madt_phys = Some(addr),
                b"HPET" if hpet_phys.is_none() => hpet_phys = Some(addr),
                _ => {}
            }
        }
    } else {
        for addr in acpi::parse_rsdt_entries(root)
            .unwrap_or_else(|e| panic!("M3: invalid RSDT at {root_phys:#018x}: {e:?}"))
        {
            let hdr_bytes = map_sdt(addr, None);
            let hdr = acpi::parse_sdt_header(hdr_bytes)
                .unwrap_or_else(|e| panic!("M3: invalid SDT at {addr:#018x}: {e:?}"));
            match &hdr.signature {
                b"APIC" if madt_phys.is_none() => madt_phys = Some(addr),
                b"HPET" if hpet_phys.is_none() => hpet_phys = Some(addr),
                _ => {}
            }
        }
    }

    let madt_phys = madt_phys.unwrap_or_else(|| panic!("M3: MADT (APIC) table not found"));
    let madt = acpi::parse_madt(map_sdt(madt_phys, Some(b"APIC")))
        .unwrap_or_else(|e| panic!("M3: invalid MADT at {madt_phys:#018x}: {e:?}"));

    let mut hpet = None;
    let mut final_hpet_phys = hpet_phys;
    if let Some(hp) = hpet_phys {
        match acpi::parse_hpet(map_sdt(hp, Some(b"HPET"))) {
            Ok(h) => {
                kinfo!(
                    "M3: hpet table phys={:#018x} space_id={} address={:#018x} min_tick_fs={} hpet_number={}",
                    hp,
                    h.base_address.space_id,
                    h.base_address.address,
                    h.minimum_tick_fs,
                    h.hpet_number
                );
                hpet = Some(h);
            }
            Err(e) => {
                kwarn!(
                    "M3: HPET table invalid at {:#018x}: {:?} (fallback later)",
                    hp,
                    e
                );
                final_hpet_phys = None;
            }
        }
    } else {
        kwarn!("M3: HPET table not found (fallback later)");
    }

    let ioapic0 = madt
        .io_apics
        .iter()
        .flatten()
        .next()
        .map(|a| a.address as u64)
        .unwrap_or(0);

    kinfo!(
        "M3: acpi rsdp_phys={:#018x} mode={} madt={:#018x} hpet={:#018x} lapic_madt={:#018x} ioapic0={:#018x}",
        rsdp_phys,
        mode,
        madt_phys,
        final_hpet_phys.unwrap_or(0),
        madt.local_apic_address,
        ioapic0
    );

    AcpiInfo {
        rsdp_phys,
        mode,
        madt_phys,
        hpet_phys: final_hpet_phys,
        madt,
        hpet,
    }
}
