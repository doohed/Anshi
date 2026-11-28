//! The parts of UEFI the bootloader uses, declared by hand from the UEFI
//! specification: the system table, boot services, and the loaded image,
//! file system and graphics output protocols. Function pointers the
//! bootloader never calls are left as `usize` placeholders, which keep
//! every table's layout without spelling out signatures nobody needs.
//!
//! Boot services are only valid until exit_boot_services(); nothing here
//! may be called after it.

use core::ffi::c_void;
use core::fmt;

pub type Handle = *mut c_void;
pub type Status = usize;

pub const SUCCESS: Status = 0;
const ERROR: Status = 1 << 63;
pub const LOAD_ERROR: Status = ERROR | 1;
pub const UNSUPPORTED: Status = ERROR | 3;
pub const NOT_FOUND: Status = ERROR | 14;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Guid(u32, u16, u16, [u8; 8]);

pub const LOADED_IMAGE_GUID: Guid = Guid(0x5b1b31a1, 0x9562, 0x11d2, [0x8e, 0x3f, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
pub const SIMPLE_FILE_SYSTEM_GUID: Guid =
    Guid(0x964e5b22, 0x6459, 0x11d2, [0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
pub const GRAPHICS_OUTPUT_GUID: Guid =
    Guid(0x9042a9de, 0x23dc, 0x4a38, [0x96, 0xfb, 0x7a, 0xde, 0xd0, 0x80, 0x51, 0x6a]);
pub const ACPI_20_TABLE_GUID: Guid = Guid(0x8868e871, 0xe4f1, 0x11d3, [0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81]);
pub const ACPI_10_TABLE_GUID: Guid = Guid(0xeb9d2d30, 0x2d88, 0x11d3, [0x9a, 0x16, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d]);

#[repr(C)]
struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
pub struct SystemTable {
    hdr: TableHeader,
    firmware_vendor: *const u16,
    firmware_revision: u32,
    console_in_handle: Handle,
    con_in: *mut c_void,
    pub console_out_handle: Handle,
    con_out: *mut TextOutput,
    standard_error_handle: Handle,
    std_err: *mut TextOutput,
    runtime_services: *mut c_void,
    boot_services: *mut BootServices,
    number_of_table_entries: usize,
    configuration_table: *const ConfigurationTable,
}

#[repr(C)]
struct TextOutput {
    reset: usize,
    output_string: unsafe extern "efiapi" fn(*mut TextOutput, *const u16) -> Status,
}

#[repr(C)]
pub struct ConfigurationTable {
    pub vendor_guid: Guid,
    pub vendor_table: *mut c_void,
}

#[repr(C)]
struct BootServices {
    hdr: TableHeader,
    raise_tpl: usize,
    restore_tpl: usize,
    allocate_pages: unsafe extern "efiapi" fn(u32, u32, usize, *mut u64) -> Status,
    free_pages: usize,
    get_memory_map: unsafe extern "efiapi" fn(*mut usize, *mut u8, *mut usize, *mut usize, *mut u32) -> Status,
    allocate_pool: unsafe extern "efiapi" fn(u32, usize, *mut *mut u8) -> Status,
    free_pool: usize,
    create_event: usize,
    set_timer: usize,
    wait_for_event: usize,
    signal_event: usize,
    close_event: usize,
    check_event: usize,
    install_protocol_interface: usize,
    reinstall_protocol_interface: usize,
    uninstall_protocol_interface: usize,
    handle_protocol: unsafe extern "efiapi" fn(Handle, *const Guid, *mut *mut c_void) -> Status,
    reserved: usize,
    register_protocol_notify: usize,
    locate_handle: usize,
    locate_device_path: usize,
    install_configuration_table: usize,
    load_image: usize,
    start_image: usize,
    exit: usize,
    unload_image: usize,
    exit_boot_services: unsafe extern "efiapi" fn(Handle, usize) -> Status,
    get_next_monotonic_count: usize,
    stall: unsafe extern "efiapi" fn(usize) -> Status,
    set_watchdog_timer: unsafe extern "efiapi" fn(usize, u64, usize, *const u16) -> Status,
    connect_controller: usize,
    disconnect_controller: usize,
    open_protocol: usize,
    close_protocol: usize,
    open_protocol_information: usize,
    protocols_per_handle: usize,
    locate_handle_buffer: usize,
    locate_protocol: unsafe extern "efiapi" fn(*const Guid, *mut c_void, *mut *mut c_void) -> Status,
}

#[repr(C)]
pub struct LoadedImage {
    revision: u32,
    parent_handle: Handle,
    system_table: *mut SystemTable,
    pub device_handle: Handle,
}

#[repr(C)]
pub struct SimpleFileSystem {
    revision: u64,
    open_volume: unsafe extern "efiapi" fn(*mut SimpleFileSystem, *mut *mut File) -> Status,
}

#[repr(C)]
pub struct File {
    revision: u64,
    open: unsafe extern "efiapi" fn(*mut File, *mut *mut File, *const u16, u64, u64) -> Status,
    close: unsafe extern "efiapi" fn(*mut File) -> Status,
    delete: usize,
    read: unsafe extern "efiapi" fn(*mut File, *mut usize, *mut u8) -> Status,
    write: usize,
    get_position: unsafe extern "efiapi" fn(*mut File, *mut u64) -> Status,
    set_position: unsafe extern "efiapi" fn(*mut File, u64) -> Status,
}

#[repr(C)]
pub struct GraphicsOutput {
    query_mode: usize,
    set_mode: usize,
    blt: usize,
    pub mode: *const GopMode,
}

#[repr(C)]
pub struct GopMode {
    pub max_mode: u32,
    pub mode: u32,
    pub info: *const GopModeInfo,
    pub size_of_info: usize,
    pub frame_buffer_base: u64,
    pub frame_buffer_size: usize,
}

pub const PIXEL_RGB: u32 = 0;
pub const PIXEL_BGR: u32 = 1;
pub const PIXEL_BITMASK: u32 = 2;

#[repr(C)]
pub struct GopModeInfo {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
    pub reserved_mask: u32,
    pub pixels_per_scan_line: u32,
}

/// One entry of the firmware memory map. Entries are `descriptor_size`
/// bytes apart, which may be more than this struct.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryDescriptor {
    pub kind: u32,
    pub physical_start: u64,
    pub virtual_start: u64,
    pub number_of_pages: u64,
    pub attribute: u64,
}

// Memory types (EFI_MEMORY_TYPE).
pub const LOADER_CODE: u32 = 1;
pub const LOADER_DATA: u32 = 2;
pub const BOOT_SERVICES_CODE: u32 = 3;
pub const BOOT_SERVICES_DATA: u32 = 4;
pub const RUNTIME_SERVICES_CODE: u32 = 5;
pub const RUNTIME_SERVICES_DATA: u32 = 6;
pub const CONVENTIONAL: u32 = 7;
pub const UNUSABLE: u32 = 8;
pub const ACPI_RECLAIM: u32 = 9;
pub const ACPI_NVS: u32 = 10;

const ALLOCATE_ANY_PAGES: u32 = 0;
const FILE_MODE_READ: u64 = 1;

/// A failed step: what was being done, and the firmware's status code.
pub struct Error(pub &'static str, pub Status);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.1 {
            SUCCESS => f.write_str(self.0),
            status => write!(f, "{} (status {:#x})", self.0, status),
        }
    }
}

pub type Result<T> = core::result::Result<T, Error>;

fn check(status: Status, what: &'static str) -> Result<()> {
    if status == SUCCESS { Ok(()) } else { Err(Error(what, status)) }
}

static mut SYSTEM_TABLE: *mut SystemTable = core::ptr::null_mut();

/// Records the system table; everything below goes through it.
///
/// # Safety
/// `st` must be the system table the firmware passed to efi_main().
pub unsafe fn init(st: *mut SystemTable) {
    unsafe { SYSTEM_TABLE = st };
}

fn st() -> &'static SystemTable {
    unsafe { &*SYSTEM_TABLE }
}

fn bs() -> &'static BootServices {
    unsafe { &*st().boot_services }
}

/// `core::fmt` sink for the firmware console. Turns `\n` into `\r\n`.
pub struct Console;

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let out = st().con_out;
        let mut buf = [0u16; 129];
        let mut n = 0;
        for c in s.chars() {
            if c == '\n' {
                buf[n] = '\r' as u16;
                n += 1;
            }
            n += c.encode_utf16(&mut buf[n..n + 2]).len();
            if n >= 126 || c == '\n' {
                buf[n] = 0;
                unsafe { (out_string(out))(out, buf.as_ptr()) };
                n = 0;
            }
        }
        if n > 0 {
            buf[n] = 0;
            unsafe { (out_string(out))(out, buf.as_ptr()) };
        }
        Ok(())
    }
}

fn out_string(out: *mut TextOutput) -> unsafe extern "efiapi" fn(*mut TextOutput, *const u16) -> Status {
    unsafe { (*out).output_string }
}

#[macro_export]
macro_rules! println {
    ($($arg:tt)*) => {{
        use core::fmt::Write;
        let _ = writeln!($crate::efi::Console, $($arg)*);
    }};
}

/// Turns off the firmware's watchdog, which otherwise resets the machine
/// if boot services are still running five minutes after start.
pub fn disable_watchdog() {
    unsafe { (bs().set_watchdog_timer)(0, 0, 0, core::ptr::null()) };
}

pub fn stall_ms(ms: usize) {
    unsafe { (bs().stall)(ms * 1000) };
}

/// `count` zeroed, contiguous 4 KiB pages anywhere in memory, as a
/// physical address (which firmware identity-maps, so it's also a
/// pointer until the kernel's page tables take over).
pub fn alloc_pages(count: usize, what: &'static str) -> Result<u64> {
    let mut phys = 0u64;
    check(unsafe { (bs().allocate_pages)(ALLOCATE_ANY_PAGES, LOADER_DATA, count, &mut phys) }, what)?;
    unsafe { core::ptr::write_bytes(phys as *mut u8, 0, count * 4096) };
    Ok(phys)
}

fn handle_protocol<T>(handle: Handle, guid: &Guid, what: &'static str) -> Result<*mut T> {
    let mut iface = core::ptr::null_mut();
    check(unsafe { (bs().handle_protocol)(handle, guid, &mut iface) }, what)?;
    Ok(iface.cast())
}

/// The root directory of the volume this program was loaded from.
pub fn boot_volume(image: Handle) -> Result<*mut File> {
    let loaded: *mut LoadedImage = handle_protocol(image, &LOADED_IMAGE_GUID, "no loaded image protocol")?;
    let device = unsafe { (*loaded).device_handle };
    let fs: *mut SimpleFileSystem =
        handle_protocol(device, &SIMPLE_FILE_SYSTEM_GUID, "the boot volume has no file system")?;
    let mut root = core::ptr::null_mut();
    check(unsafe { ((*fs).open_volume)(fs, &mut root) }, "cannot open the boot volume")?;
    Ok(root)
}

/// The whole of the file at `path` (with `/` or `\` separators), read
/// into freshly allocated pages. Err with NOT_FOUND if it doesn't exist.
pub fn read_file(root: *mut File, path: &str) -> Result<&'static [u8]> {
    let mut name = [0u16; 256];
    if path.len() >= name.len() {
        return Err(Error("file path too long", SUCCESS));
    }
    for (slot, c) in name.iter_mut().zip(path.chars()) {
        *slot = if c == '/' { '\\' as u16 } else { c as u16 };
    }

    let mut file = core::ptr::null_mut();
    check(unsafe { ((*root).open)(root, &mut file, name.as_ptr(), FILE_MODE_READ, 0) }, "cannot open file")?;
    let f = unsafe { &*file };
    let result = (|| {
        // Seeking to u64::MAX moves to the end of the file, which gives
        // its size without the variable-length file info structure.
        let mut size = 0u64;
        check(unsafe { (f.set_position)(file, u64::MAX) }, "cannot seek")?;
        check(unsafe { (f.get_position)(file, &mut size) }, "cannot seek")?;
        check(unsafe { (f.set_position)(file, 0) }, "cannot seek")?;
        let buf = alloc_pages((size as usize).div_ceil(4096).max(1), "out of memory reading a file")? as *mut u8;
        let mut done = 0;
        while done < size as usize {
            let mut n = size as usize - done;
            check(unsafe { (f.read)(file, &mut n, buf.add(done)) }, "cannot read file")?;
            if n == 0 {
                return Err(Error("file ended early", SUCCESS));
            }
            done += n;
        }
        Ok(unsafe { core::slice::from_raw_parts(buf, size as usize) })
    })();
    unsafe { (f.close)(file) };
    result
}

/// The graphics output of the console's display, or of any display.
pub fn graphics_output() -> Option<&'static GraphicsOutput> {
    let console = handle_protocol(st().console_out_handle, &GRAPHICS_OUTPUT_GUID, "");
    let gop: *mut GraphicsOutput = match console {
        Ok(gop) => gop,
        Err(_) => {
            let mut iface = core::ptr::null_mut();
            let status = unsafe { (bs().locate_protocol)(&GRAPHICS_OUTPUT_GUID, core::ptr::null_mut(), &mut iface) };
            if status != SUCCESS {
                return None;
            }
            iface.cast()
        }
    };
    unsafe { gop.as_ref() }
}

/// The firmware's configuration tables (ACPI, SMBIOS, ...).
pub fn configuration_tables() -> &'static [ConfigurationTable] {
    let st = st();
    unsafe { core::slice::from_raw_parts(st.configuration_table, st.number_of_table_entries) }
}

/// A snapshot of the firmware memory map, read into a caller's buffer.
pub struct MemoryMap {
    pub buf: *mut u8,
    pub size: usize,
    pub key: usize,
    pub descriptor_size: usize,
}

impl MemoryMap {
    pub fn descriptors(&self) -> impl Iterator<Item = MemoryDescriptor> + '_ {
        (0..self.size / self.descriptor_size)
            .map(|i| unsafe { self.buf.add(i * self.descriptor_size).cast::<MemoryDescriptor>().read_unaligned() })
    }
}

/// Reads the current memory map into `buf` (`capacity` bytes).
pub fn memory_map(buf: *mut u8, capacity: usize) -> Result<MemoryMap> {
    let mut map = MemoryMap { buf, size: capacity, key: 0, descriptor_size: 0 };
    let mut version = 0u32;
    let status =
        unsafe { (bs().get_memory_map)(&mut map.size, buf, &mut map.key, &mut map.descriptor_size, &mut version) };
    check(status, "cannot read the memory map")?;
    Ok(map)
}

/// Ends boot services. On success the firmware is gone: no console, no
/// allocation, nothing in this module works any more.
pub fn exit_boot_services(image: Handle, key: usize) -> Status {
    unsafe { (bs().exit_boot_services)(image, key) }
}
