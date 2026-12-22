//! Pure ACPI table parsing helpers.
//!
//! The kernel owns memory mapping and physical memory access. This module only
//! validates table structure/checksums and extracts fields from byte slices.

/// ACPI Root System Description Pointer (v1/v2) parsed fields.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Rsdp {
    /// Physical address of RSDT (ACPI v1).
    pub rsdt_address: u32,
    /// Physical address of XSDT (ACPI v2+), if present.
    pub xsdt_address: Option<u64>,
    /// ACPI revision from the RSDP.
    pub revision: u8,
}

impl Rsdp {
    /// Preferred root table physical address (XSDT when valid/present).
    pub fn root_table_address(self) -> u64 {
        self.xsdt_address.unwrap_or(self.rsdt_address as u64)
    }

    /// Preferred root table mode name.
    pub fn mode_name(self) -> &'static str {
        if self.xsdt_address.is_some() {
            "XSDT"
        } else {
            "RSDT"
        }
    }
}

/// Common SDT header.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct SdtHeader {
    /// 4-byte ASCII signature.
    pub signature: [u8; 4],
    /// Total table length including header.
    pub length: u32,
    /// Table revision.
    pub revision: u8,
    /// Checksum byte.
    pub checksum: u8,
}

/// Local APIC MADT entry (type 0).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct LocalApic {
    /// ACPI processor ID.
    pub processor_id: u8,
    /// Local APIC ID.
    pub apic_id: u8,
    /// Flags (bit 0 = enabled, bit 1 = online capable).
    pub flags: u32,
}

/// I/O APIC MADT entry (type 1).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct IoApic {
    /// I/O APIC ID.
    pub id: u8,
    /// Physical MMIO address.
    pub address: u32,
    /// Global system interrupt base.
    pub gsi_base: u32,
}

/// Interrupt Source Override MADT entry (type 2).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct InterruptOverride {
    /// Bus source (ISA = 0).
    pub bus: u8,
    /// Source IRQ.
    pub source: u8,
    /// Global system interrupt.
    pub gsi: u32,
    /// MPS INTI flags.
    pub flags: u16,
}

/// Local APIC NMI MADT entry (type 4).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct LocalApicNmi {
    /// ACPI processor UID (0xff means all).
    pub processor_uid: u8,
    /// MPS INTI flags.
    pub flags: u16,
    /// LINTn (0 or 1).
    pub lint: u8,
}

/// Parsed MADT data.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Madt {
    /// Local APIC physical address from MADT header (or type 5 override).
    pub local_apic_address: u64,
    /// Whether legacy dual 8259 PICs are present.
    pub dual_8259_legacy: bool,
    /// Local APIC entries (type 0), capped.
    pub local_apics: [Option<LocalApic>; MAX_MADT_LOCAL_APICS],
    /// Number of valid local APIC entries.
    pub local_apic_count: usize,
    /// I/O APIC entries (type 1), capped.
    pub io_apics: [Option<IoApic>; MAX_MADT_IO_APICS],
    /// Number of valid I/O APIC entries.
    pub io_apic_count: usize,
    /// Interrupt overrides (type 2), capped.
    pub overrides: [Option<InterruptOverride>; MAX_MADT_OVERRIDES],
    /// Number of valid override entries.
    pub override_count: usize,
    /// Local APIC NMI entries (type 4), capped.
    pub lapic_nmis: [Option<LocalApicNmi>; MAX_MADT_LAPIC_NMIS],
    /// Number of valid NMI entries.
    pub lapic_nmi_count: usize,
    /// Whether type 5 override was seen.
    pub has_address_override: bool,
}

/// HPET generic address structure (minimal).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct GenericAddress {
    /// Address space ID (0 = system memory).
    pub space_id: u8,
    /// Register bit width.
    pub bit_width: u8,
    /// Register bit offset.
    pub bit_offset: u8,
    /// Access size.
    pub access_size: u8,
    /// Address.
    pub address: u64,
}

/// Parsed HPET table.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Hpet {
    /// Hardware revision.
    pub hardware_rev: u8,
    /// Number of comparators minus one.
    pub comparator_count: u8,
    /// 64-bit counter capable.
    pub counter_size_64: bool,
    /// Legacy replacement route capable.
    pub legacy_replacement: bool,
    /// PCI vendor ID.
    pub pci_vendor_id: u16,
    /// Base address GAS.
    pub base_address: GenericAddress,
    /// HPET number.
    pub hpet_number: u8,
    /// Minimum tick in femtoseconds from the ACPI table (may be 0; MMIO period is authoritative).
    pub minimum_tick_fs: u32,
    /// Page protection / OEM attribute.
    pub page_protection: u8,
}

/// ACPI parsing error.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum AcpiError {
    /// Buffer too small for header/structure.
    TooSmall,
    /// Signature mismatch.
    BadSignature,
    /// Checksum invalid.
    BadChecksum,
    /// Revision not supported for this structure.
    UnsupportedRevision,
    /// Length field invalid.
    InvalidLength,
    /// Entry length invalid.
    InvalidEntryLength,
    /// Address field invalid.
    InvalidAddress,
    /// Unsupported address space.
    UnsupportedAddressSpace,
    /// Required field was zero/invalid.
    InvalidField,
}

const RSDP_V1_LEN: usize = 20;
const RSDP_V2_MIN_LEN: usize = 36;
const SDT_HEADER_LEN: usize = 36;
const MADT_MIN_LEN: usize = SDT_HEADER_LEN + 8;
const HPET_LEN: usize = 56;

/// Maximum MADT local APIC entries accepted.
pub const MAX_MADT_LOCAL_APICS: usize = 64;
/// Maximum MADT I/O APIC entries accepted.
pub const MAX_MADT_IO_APICS: usize = 8;
/// Maximum MADT interrupt override entries accepted.
pub const MAX_MADT_OVERRIDES: usize = 32;
/// Maximum MADT local APIC NMI entries accepted.
pub const MAX_MADT_LAPIC_NMIS: usize = 16;

fn read_u16(bytes: &[u8], off: usize) -> Result<u16, AcpiError> {
    let b = bytes.get(off..off + 2).ok_or(AcpiError::TooSmall)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32(bytes: &[u8], off: usize) -> Result<u32, AcpiError> {
    let b = bytes.get(off..off + 4).ok_or(AcpiError::TooSmall)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u64(bytes: &[u8], off: usize) -> Result<u64, AcpiError> {
    let b = bytes.get(off..off + 8).ok_or(AcpiError::TooSmall)?;
    Ok(u64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

fn checksum_ok(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |acc, b| acc.wrapping_add(*b)) == 0
}

/// Parses an RSDP (v1 or v2) from bytes.
pub fn parse_rsdp(bytes: &[u8]) -> Result<Rsdp, AcpiError> {
    if bytes.len() < RSDP_V1_LEN {
        return Err(AcpiError::TooSmall);
    }
    if &bytes[0..8] != b"RSD PTR " {
        return Err(AcpiError::BadSignature);
    }
    let revision = bytes[15];
    if revision == 0 {
        if !checksum_ok(&bytes[..RSDP_V1_LEN]) {
            return Err(AcpiError::BadChecksum);
        }
        let rsdt_address = read_u32(bytes, 16)?;
        if rsdt_address == 0 {
            return Err(AcpiError::InvalidAddress);
        }
        return Ok(Rsdp {
            rsdt_address,
            xsdt_address: None,
            revision,
        });
    }
    if bytes.len() < RSDP_V2_MIN_LEN {
        return Err(AcpiError::TooSmall);
    }
    let length = read_u32(bytes, 20)? as usize;
    if length < RSDP_V2_MIN_LEN || length > bytes.len() {
        return Err(AcpiError::InvalidLength);
    }
    if !checksum_ok(&bytes[..RSDP_V1_LEN]) || !checksum_ok(&bytes[..length]) {
        return Err(AcpiError::BadChecksum);
    }
    let rsdt_address = read_u32(bytes, 16)?;
    let xsdt_address = read_u64(bytes, 24)?;
    if rsdt_address == 0 && xsdt_address == 0 {
        return Err(AcpiError::InvalidAddress);
    }
    Ok(Rsdp {
        rsdt_address,
        xsdt_address: if xsdt_address == 0 {
            None
        } else {
            Some(xsdt_address)
        },
        revision,
    })
}

/// Parses a generic SDT header.
pub fn parse_sdt_header(bytes: &[u8]) -> Result<SdtHeader, AcpiError> {
    if bytes.len() < SDT_HEADER_LEN {
        return Err(AcpiError::TooSmall);
    }
    let mut signature = [0u8; 4];
    signature.copy_from_slice(&bytes[0..4]);
    let length = read_u32(bytes, 4)?;
    if (length as usize) < SDT_HEADER_LEN {
        return Err(AcpiError::InvalidLength);
    }
    Ok(SdtHeader {
        signature,
        length,
        revision: bytes[8],
        checksum: bytes[9],
    })
}

/// Validates SDT signature, length bounds and checksum.
pub fn validate_sdt(bytes: &[u8], expected_signature: &[u8; 4]) -> Result<SdtHeader, AcpiError> {
    let header = parse_sdt_header(bytes)?;
    if &header.signature != expected_signature {
        return Err(AcpiError::BadSignature);
    }
    let len = header.length as usize;
    if len > bytes.len() {
        return Err(AcpiError::TooSmall);
    }
    if !checksum_ok(&bytes[..len]) {
        return Err(AcpiError::BadChecksum);
    }
    Ok(header)
}

/// Returns the RSDT entry list (32-bit physical addresses).
pub fn parse_rsdt_entries<'a>(
    bytes: &'a [u8],
) -> Result<impl Iterator<Item = u64> + 'a, AcpiError> {
    let header = validate_sdt(bytes, b"RSDT")?;
    let len = header.length as usize;
    let entries = &bytes[SDT_HEADER_LEN..len];
    if !entries.len().is_multiple_of(4) {
        return Err(AcpiError::InvalidLength);
    }
    Ok(entries
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c) as u64))
}

/// Returns the XSDT entry list (64-bit physical addresses).
pub fn parse_xsdt_entries<'a>(
    bytes: &'a [u8],
) -> Result<impl Iterator<Item = u64> + 'a, AcpiError> {
    let header = validate_sdt(bytes, b"XSDT")?;
    let len = header.length as usize;
    let entries = &bytes[SDT_HEADER_LEN..len];
    if !entries.len().is_multiple_of(8) {
        return Err(AcpiError::InvalidLength);
    }
    Ok(entries
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| u64::from_le_bytes(*c)))
}

/// Parses a MADT table.
pub fn parse_madt(bytes: &[u8]) -> Result<Madt, AcpiError> {
    let header = validate_sdt(bytes, b"APIC")?;
    let len = header.length as usize;
    if len < MADT_MIN_LEN {
        return Err(AcpiError::InvalidLength);
    }
    let mut madt = Madt {
        local_apic_address: read_u32(bytes, 36)? as u64,
        dual_8259_legacy: (read_u32(bytes, 40)? & 1) != 0,
        local_apics: [None; MAX_MADT_LOCAL_APICS],
        local_apic_count: 0,
        io_apics: [None; MAX_MADT_IO_APICS],
        io_apic_count: 0,
        overrides: [None; MAX_MADT_OVERRIDES],
        override_count: 0,
        lapic_nmis: [None; MAX_MADT_LAPIC_NMIS],
        lapic_nmi_count: 0,
        has_address_override: false,
    };

    let mut off = SDT_HEADER_LEN + 8;
    while off < len {
        if off + 2 > len {
            return Err(AcpiError::InvalidEntryLength);
        }
        let kind = bytes[off];
        let entry_len = bytes[off + 1] as usize;
        if entry_len < 2 || off + entry_len > len {
            return Err(AcpiError::InvalidEntryLength);
        }
        match kind {
            0 if entry_len >= 8 => {
                if madt.local_apic_count < MAX_MADT_LOCAL_APICS {
                    madt.local_apics[madt.local_apic_count] = Some(LocalApic {
                        processor_id: bytes[off + 2],
                        apic_id: bytes[off + 3],
                        flags: read_u32(bytes, off + 4)?,
                    });
                    madt.local_apic_count += 1;
                }
            }
            1 if entry_len >= 12 => {
                if madt.io_apic_count < MAX_MADT_IO_APICS {
                    madt.io_apics[madt.io_apic_count] = Some(IoApic {
                        id: bytes[off + 2],
                        address: read_u32(bytes, off + 4)?,
                        gsi_base: read_u32(bytes, off + 8)?,
                    });
                    madt.io_apic_count += 1;
                }
            }
            2 if entry_len >= 10 => {
                if madt.override_count < MAX_MADT_OVERRIDES {
                    madt.overrides[madt.override_count] = Some(InterruptOverride {
                        bus: bytes[off + 2],
                        source: bytes[off + 3],
                        gsi: read_u32(bytes, off + 4)?,
                        flags: read_u16(bytes, off + 8)?,
                    });
                    madt.override_count += 1;
                }
            }
            4 if entry_len >= 6 => {
                if madt.lapic_nmi_count < MAX_MADT_LAPIC_NMIS {
                    madt.lapic_nmis[madt.lapic_nmi_count] = Some(LocalApicNmi {
                        processor_uid: bytes[off + 2],
                        flags: read_u16(bytes, off + 3)?,
                        lint: bytes[off + 5],
                    });
                    madt.lapic_nmi_count += 1;
                }
            }
            5 if entry_len >= 12 => {
                madt.local_apic_address = read_u64(bytes, off + 4)?;
                madt.has_address_override = true;
            }
            _ => {
                // Unknown/unsupported types are ignored as long as length is valid.
            }
        }
        off += entry_len;
    }
    if off != len {
        return Err(AcpiError::InvalidLength);
    }
    if madt.local_apic_address == 0 {
        return Err(AcpiError::InvalidAddress);
    }
    Ok(madt)
}

/// Parses an HPET table.
pub fn parse_hpet(bytes: &[u8]) -> Result<Hpet, AcpiError> {
    let header = validate_sdt(bytes, b"HPET")?;
    let len = header.length as usize;
    if len < HPET_LEN {
        return Err(AcpiError::InvalidLength);
    }
    let block_id = read_u32(bytes, 36)?;
    // Generic Address Structure at offset 40.
    let space_id = bytes[40];
    let bit_width = bytes[41];
    let bit_offset = bytes[42];
    let access_size = bytes[43];
    let base_address = read_u64(bytes, 44)?;
    if space_id != 0 {
        return Err(AcpiError::UnsupportedAddressSpace);
    }
    if base_address == 0 || !base_address.is_multiple_of(8) {
        return Err(AcpiError::InvalidAddress);
    }
    let hpet_number = bytes[52];
    // ACPI minimum clock tick is informational; the authoritative period lives in
    // HPET MMIO capabilities and is validated in commit 4.
    let minimum_tick = read_u16(bytes, 53)? as u32;
    let page_protection = bytes[55];
    Ok(Hpet {
        hardware_rev: (block_id & 0xff) as u8,
        comparator_count: ((block_id >> 8) & 0x1f) as u8,
        counter_size_64: ((block_id >> 13) & 1) != 0,
        legacy_replacement: ((block_id >> 15) & 1) != 0,
        pci_vendor_id: ((block_id >> 16) & 0xffff) as u16,
        base_address: GenericAddress {
            space_id,
            bit_width,
            bit_offset,
            access_size,
            address: base_address,
        },
        hpet_number,
        minimum_tick_fs: minimum_tick,
        page_protection,
    })
}
