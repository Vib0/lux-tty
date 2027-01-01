//! Serial ports on Windows: what the system says exists, overlapped reading and writing.

use std::io;
use std::mem::{self, size_of};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use tokio::sync::{mpsc, watch};
use tty_core::{DataBits, FlowControl, Parity, SerialSettings, StopBits};
use tty_lang::{t, tf};
use tty_session::{
    DropGuard, End, FromProgram, OUTPUT_QUEUE, SERIAL_TX_LIMIT, SERIAL_TX_QUEUE, TxChunk, Wire,
    WireInput,
};

use windows_sys::Win32::Devices::Communication::{
    COMMTIMEOUTS, ClearCommError, DCB, EVENPARITY, GetCommState, MARKPARITY, NOPARITY, ODDPARITY,
    ONE5STOPBITS, ONESTOPBIT, PURGE_RXCLEAR, PURGE_TXCLEAR, PurgeComm, SPACEPARITY, SetCommState,
    SetCommTimeouts, TWOSTOPBITS,
};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SPDRP_FRIENDLYNAME,
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, SetupDiGetDeviceRegistryPropertyW,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
    ERROR_OPERATION_ABORTED, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, ERROR_SUCCESS,
    GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Ioctl::GUID_DEVINTERFACE_COMPORT;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects,
};

use crate::dcb;
use crate::gate::{self, PortGate, PortGateGuard};
use crate::{
    PortInfo, SendOutcome, SerialError, canonical_port, device_path, send_output, sort_ports,
};

const INFINITE: u32 = 0xFFFF_FFFF;

/// A serial handle or event, closed when the last owner lets go.
struct OwnedHandle(HANDLE);

// Handles are owned by the thread that closes them and can be waited on from any thread.
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    fn new(handle: HANDLE) -> Option<OwnedHandle> {
        (!handle.is_null() && handle != INVALID_HANDLE_VALUE).then_some(OwnedHandle(handle))
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// Owns the serial port handle and its close-completion gate.
/// Field order ensures `CloseHandle` finishes BEFORE `_gate` wakes waiting `open_serial` calls.
struct OwnedPort {
    handle: OwnedHandle,
    _gate: PortGateGuard,
}

impl OwnedPort {
    fn raw(&self) -> HANDLE {
        self.handle.raw()
    }
}

pub fn try_list_ports(_sysfs_only: bool) -> Result<Vec<PortInfo>, SerialError> {
    let mut ports = registry_ports()?;
    let friendly = friendly_names();
    for port in &mut ports {
        if let Some((_, description)) = friendly
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&port.name))
        {
            port.description.clone_from(description);
        }
    }
    sort_ports(&mut ports);
    Ok(ports)
}

pub fn port_exists(port: &str) -> bool {
    let wanted = canonical_port(port);
    try_list_ports(false)
        .unwrap_or_default()
        .iter()
        .any(|info| info.name.eq_ignore_ascii_case(&wanted))
}

/// Reads the ports the kernel says are really there: `HKLM\HARDWARE\DEVICEMAP\SERIALCOMM`.
fn registry_ports() -> Result<Vec<PortInfo>, SerialError> {
    let mut ports = Vec::new();
    let key_path: Vec<u16> = "HARDWARE\\DEVICEMAP\\SERIALCOMM"
        .encode_utf16()
        .chain([0])
        .collect();
    let mut key: HKEY = ptr::null_mut();
    let status =
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, key_path.as_ptr(), 0, KEY_READ, &mut key) };
    if status == ERROR_FILE_NOT_FOUND {
        // Windows only creates SERIALCOMM once a serial driver is present; absence means 0 ports.
        return Ok(ports);
    }
    if status != ERROR_SUCCESS {
        return Err(SerialError::Io(
            io::Error::from_raw_os_error(status as i32).to_string(),
        ));
    }
    let mut index = 0u32;
    let mut enum_err = None;
    loop {
        let mut name = [0u16; 256];
        let mut name_len = name.len() as u32;
        let mut data = [0u8; 1024];
        let mut data_len = data.len() as u32;
        let mut kind = 0u32;
        let result = unsafe {
            RegEnumValueW(
                key,
                index,
                name.as_mut_ptr(),
                &mut name_len,
                ptr::null(),
                &mut kind,
                data.as_mut_ptr(),
                &mut data_len,
            )
        };
        if result == ERROR_NO_MORE_ITEMS {
            break;
        }
        if result == ERROR_MORE_DATA {
            index += 1;
            continue;
        }
        if result != ERROR_SUCCESS {
            enum_err = Some(result);
            break;
        }
        if kind == REG_SZ && data_len >= 2 {
            let bytes = &data[..(data_len as usize).min(data.len())];
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect();
            let port = String::from_utf16_lossy(&units);
            let port = port.trim_matches('\0').trim();
            if !port.is_empty() {
                let name = canonical_port(port);
                if !ports.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
                    ports.push(PortInfo {
                        name,
                        description: String::new(),
                        stable_path: None,
                    });
                }
            }
        }
        index += 1;
    }
    unsafe {
        RegCloseKey(key);
    }
    if let Some(code) = enum_err {
        return Err(SerialError::Io(
            io::Error::from_raw_os_error(code as i32).to_string(),
        ));
    }
    Ok(ports)
}

/// Friendly descriptions from SetupAPI, such as `USB-SERIAL CH340 (COM3)`.
fn friendly_names() -> Vec<(String, String)> {
    let mut names = Vec::new();
    unsafe {
        let set = SetupDiGetClassDevsW(
            &GUID_DEVINTERFACE_COMPORT,
            ptr::null(),
            ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if set == -1_isize {
            return names;
        }
        let mut index = 0u32;
        loop {
            let mut interface = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInterfaces(
                set,
                ptr::null(),
                &GUID_DEVINTERFACE_COMPORT,
                index,
                &mut interface,
            ) == 0
            {
                break;
            }
            index += 1;
            let mut required = 0u32;
            SetupDiGetDeviceInterfaceDetailW(
                set,
                &interface,
                ptr::null_mut(),
                0,
                &mut required,
                ptr::null_mut(),
            );
            if (required as usize) < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() {
                continue;
            }
            // A Vec<u32> is always aligned for the detail structure.
            let mut buffer = vec![0u32; (required as usize).div_ceil(4)];
            let detail = buffer.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            // The size of the variable-length structure itself, without the path.
            (*detail).cbSize = if cfg!(target_pointer_width = "64") {
                8
            } else {
                6
            };
            let mut info = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiGetDeviceInterfaceDetailW(
                set,
                &interface,
                detail,
                required,
                ptr::null_mut(),
                &mut info,
            ) == 0
            {
                continue;
            }
            let mut property = [0u8; 1024];
            let mut kind = 0u32;
            let mut needed = 0u32;
            if SetupDiGetDeviceRegistryPropertyW(
                set,
                &info,
                SPDRP_FRIENDLYNAME,
                &mut kind,
                property.as_mut_ptr(),
                property.len() as u32,
                &mut needed,
            ) == 0
            {
                continue;
            }
            let bytes = &property[..(needed as usize).min(property.len())];
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect();
            let len = units.iter().position(|&c| c == 0).unwrap_or(units.len());
            let friendly = String::from_utf16_lossy(&units[..len]);
            if let Some((port, description)) = split_friendly(friendly.trim()) {
                names.push((port, description));
            }
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    names
}

/// `USB-SERIAL CH340 (COM3)` gives the port and its description without the port.
fn split_friendly(friendly: &str) -> Option<(String, String)> {
    let open = friendly.rfind('(')?;
    let inside = friendly[open + 1..].strip_suffix(')')?.trim();
    let port = canonical_port(inside);
    let digits = port.strip_prefix("COM")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((port, friendly[..open].trim().to_owned()))
}

pub fn open_serial(config: &SerialSettings) -> Result<Wire, SerialError> {
    let port = config.port.trim();
    if port.is_empty() {
        return Err(SerialError::NotFound(String::new()));
    }
    let wanted = canonical_port(port);
    let ports = try_list_ports(false)?;
    if !ports
        .iter()
        .any(|info| info.name.eq_ignore_ascii_case(&wanted))
    {
        return Err(SerialError::NotFound(port.to_owned()));
    }
    let gate_key = canonical_port(port).to_ascii_uppercase();
    let (gate, gate_guard) = gate::acquire(gate_key, port)?;

    let wide: Vec<u16> = device_path(port).encode_utf16().chain([0]).collect();
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            // No sharing: another program must not read the same bytes.
            0,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(open_error(port));
    }
    let port_arc = Arc::new(OwnedPort {
        handle: OwnedHandle(raw),
        _gate: gate_guard,
    });
    configure(&port_arc.handle, config)?;

    let close_event = Arc::new(event()?);
    let read_event = Arc::new(event()?);
    let write_event = Arc::new(event()?);
    let closing = Arc::new(AtomicBool::new(false));
    let write_failed = Arc::new(AtomicBool::new(false));

    let (output, output_rx) = mpsc::channel::<FromProgram>(OUTPUT_QUEUE);
    let (input, input_rx) = WireInput::bounded(SERIAL_TX_LIMIT, SERIAL_TX_QUEUE);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (user_close_tx, user_close_rx) = watch::channel(false);

    let read_port = port_arc.clone();
    let read_gate = gate.clone();
    let read_close = close_event.clone();
    let read_ev = read_event.clone();
    let read_closing = closing.clone();
    let read_failed = write_failed.clone();
    let read_shutdown_tx = shutdown_tx.clone();
    let read_shutdown_rx = shutdown_rx.clone();
    let read_thread = thread::Builder::new()
        .name("serial output".into())
        .spawn(move || {
            read_loop(
                read_port,
                read_gate,
                read_ev,
                read_close,
                output,
                read_shutdown_tx,
                read_shutdown_rx,
                user_close_rx,
                read_closing,
                read_failed,
            );
        })
        .map_err(|e| SerialError::Io(e.to_string()))?;
    let _ = read_thread;

    let write_port = port_arc;
    let write_gate = gate.clone();
    let write_close = close_event.clone();
    let write_ev = write_event.clone();
    let write_closing = closing.clone();
    let write_failed_for_thread = write_failed.clone();
    let write_shutdown_tx = shutdown_tx.clone();
    let write_user_close = user_close_tx.clone();
    let spawned = thread::Builder::new()
        .name("serial input".into())
        .spawn(move || {
            write_loop(
                write_port,
                write_gate,
                write_ev,
                write_close,
                input_rx,
                write_shutdown_tx,
                shutdown_rx,
                write_user_close,
                write_closing,
                write_failed_for_thread,
            );
        });
    if let Err(e) = spawned {
        gate.mark_closing();
        closing.store(true, Ordering::Release);
        let _ = user_close_tx.send(true);
        let _ = shutdown_tx.send(true);
        unsafe {
            SetEvent(close_event.raw());
        }
        return Err(SerialError::Io(e.to_string()));
    }

    let close_guard = DropGuard::new(move || {
        gate.mark_closing();
        closing.store(true, Ordering::Release);
        let _ = user_close_tx.send(true);
        let _ = shutdown_tx.send(true);
        unsafe {
            SetEvent(close_event.raw());
        }
    });

    Ok(Wire {
        output: output_rx,
        input,
        process: None,
        close_guard: Some(close_guard),
    })
}

fn event() -> Result<OwnedHandle, SerialError> {
    let handle = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    OwnedHandle::new(handle).ok_or_else(io_error)
}

fn open_error(port: &str) -> SerialError {
    let code = unsafe { GetLastError() };
    match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => SerialError::NotFound(port.to_owned()),
        ERROR_SHARING_VIOLATION => SerialError::Busy(port.to_owned()),
        ERROR_ACCESS_DENIED => SerialError::AccessDenied(tf!(
            "Serial port {port} is in use by another program or cannot be accessed",
            port
        )),
        _ => SerialError::Io(io::Error::from_raw_os_error(code as i32).to_string()),
    }
}

fn io_error() -> SerialError {
    let code = unsafe { GetLastError() };
    SerialError::Io(io::Error::from_raw_os_error(code as i32).to_string())
}

fn dcb_fields(dcb: &DCB) -> dcb::Fields {
    dcb::Fields {
        baud: dcb.BaudRate,
        byte_size: dcb.ByteSize,
        stop_bits: dcb.StopBits,
        parity: dcb.Parity,
        bits: dcb._bitfield,
        xon_char: dcb.XonChar as u8,
        xoff_char: dcb.XoffChar as u8,
    }
}

fn restore_dcb(h: HANDLE, orig: &DCB, primary: SerialError) -> SerialError {
    if unsafe { SetCommState(h, orig) } == 0 {
        let code = unsafe { GetLastError() };
        return SerialError::Io(format!(
            "{primary} (failed to restore previous port settings: OS error {code})"
        ));
    }
    primary
}

fn configure(handle: &OwnedHandle, config: &SerialSettings) -> Result<(), SerialError> {
    let h = handle.raw();
    let mut orig: DCB = unsafe { mem::zeroed() };
    orig.DCBlength = size_of::<DCB>() as u32;
    if unsafe { GetCommState(h, &mut orig) } == 0 {
        return Err(io_error());
    }
    let mut dcb = orig;
    dcb.BaudRate = config.speed;
    dcb.ByteSize = match config.data_bits {
        DataBits::Five => 5,
        DataBits::Six => 6,
        DataBits::Seven => 7,
        DataBits::Eight => 8,
    };
    dcb.StopBits = match config.stop_bits {
        StopBits::One => ONESTOPBIT,
        StopBits::OnePointFive => ONE5STOPBITS,
        StopBits::Two => TWOSTOPBITS,
    };
    dcb.Parity = match config.parity {
        Parity::None => NOPARITY,
        Parity::Odd => ODDPARITY,
        Parity::Even => EVENPARITY,
        Parity::Mark => MARKPARITY,
        Parity::Space => SPACEPARITY,
    };
    dcb._bitfield = dcb::apply_bits(dcb._bitfield, config);
    if config.flow_control == FlowControl::XonXoff {
        dcb.XonChar = dcb::XON_CHAR as _;
        dcb.XoffChar = dcb::XOFF_CHAR as _;
    }
    if unsafe { SetCommState(h, &dcb) } == 0 {
        return Err(restore_dcb(h, &orig, io_error()));
    }
    let mut actual: DCB = unsafe { mem::zeroed() };
    actual.DCBlength = size_of::<DCB>() as u32;
    if unsafe { GetCommState(h, &mut actual) } == 0 {
        return Err(restore_dcb(h, &orig, io_error()));
    }
    if !dcb::matches(dcb_fields(&actual), dcb_fields(&dcb), config) {
        return Err(restore_dcb(
            h,
            &orig,
            SerialError::Unsupported(
                t("The serial port did not accept the requested line settings").into(),
            ),
        ));
    }
    let timeouts = COMMTIMEOUTS {
        // Return at once with whatever is buffered; when empty, wait up to 200 ms for a byte so
        // the reader stays responsive without polling or missing bytes before WaitCommEvent.
        ReadIntervalTimeout: u32::MAX,
        ReadTotalTimeoutMultiplier: u32::MAX,
        ReadTotalTimeoutConstant: 200,
        WriteTotalTimeoutMultiplier: 0,
        WriteTotalTimeoutConstant: 0,
    };
    if unsafe { SetCommTimeouts(h, &timeouts) } == 0 {
        return Err(restore_dcb(h, &orig, io_error()));
    }
    unsafe {
        PurgeComm(h, PURGE_RXCLEAR | PURGE_TXCLEAR);
    }
    Ok(())
}

/// Cancels one pending overlapped operation and waits for the driver to finish with its buffers.
unsafe fn cancel_overlapped(h: HANDLE, ov: &mut OVERLAPPED) {
    unsafe {
        CancelIoEx(h, ov);
        let mut transferred = 0u32;
        GetOverlappedResult(h, ov, &mut transferred, 1);
    }
}

fn overlapped(event: HANDLE) -> OVERLAPPED {
    unsafe {
        ResetEvent(event);
    }
    let mut ov: OVERLAPPED = unsafe { mem::zeroed() };
    ov.hEvent = event;
    ov
}

enum Wait {
    Ready,
    Closed,
    Failed,
    Timeout,
}

fn wait_io(io_event: HANDLE, close_event: HANDLE, ms: u32) -> Wait {
    let handles = [io_event, close_event];
    let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, ms) };
    if result == WAIT_OBJECT_0 {
        Wait::Ready
    } else if result == WAIT_OBJECT_0 + 1 {
        Wait::Closed
    } else if result == windows_sys::Win32::Foundation::WAIT_TIMEOUT {
        Wait::Timeout
    } else {
        Wait::Failed
    }
}

/// Waits for one overlapped operation that was already started. A timeout only checks whether
/// the output channel was let go of; the operation itself is never started again.
fn wait_done(io_event: HANDLE, close_event: HANDLE, output: &mpsc::Sender<FromProgram>) -> Wait {
    loop {
        match wait_io(io_event, close_event, 200) {
            Wait::Timeout if !output.is_closed() => {}
            Wait::Timeout => return Wait::Closed,
            other => return other,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn read_loop(
    port: Arc<OwnedPort>,
    gate: Arc<PortGate>,
    read_event: Arc<OwnedHandle>,
    close_event: Arc<OwnedHandle>,
    output: mpsc::Sender<FromProgram>,
    shutdown_tx: watch::Sender<bool>,
    mut shutdown_rx: watch::Receiver<bool>,
    mut user_close_rx: watch::Receiver<bool>,
    closing: Arc<AtomicBool>,
    write_failed: Arc<AtomicBool>,
) {
    let h = port.raw();
    let event = read_event.raw();
    let close = close_event.raw();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build();
    let Ok(runtime) = runtime else {
        gate.mark_closing();
        closing.store(true, Ordering::Release);
        let _ = shutdown_tx.send(true);
        unsafe {
            SetEvent(close);
        }
        drop(port);
        let _ = output.try_send(FromProgram::Ended(End::Lost(
            t("Serial port disconnected").into(),
        )));
        return;
    };
    let mut buf = vec![0u8; 64 * 1024];
    let mut lost = false;
    loop {
        if *shutdown_rx.borrow() || closing.load(Ordering::Acquire) || output.is_closed() {
            break;
        }
        let mut ov = overlapped(event);
        let mut got = 0u32;
        // Overlapped ReadFile takes NULL for lpNumberOfBytesRead; the transferred count always
        // comes from GetOverlappedResult.
        let ok = unsafe {
            ReadFile(
                h,
                buf.as_mut_ptr(),
                buf.len() as u32,
                ptr::null_mut(),
                &mut ov,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_OPERATION_ABORTED {
                if !closing.load(Ordering::Acquire) || write_failed.load(Ordering::Acquire) {
                    lost = true;
                }
                break;
            }
            if err != windows_sys::Win32::Foundation::ERROR_IO_PENDING {
                lost = true;
                break;
            }
            match wait_done(event, close, &output) {
                Wait::Ready => {}
                Wait::Closed => {
                    unsafe {
                        cancel_overlapped(h, &mut ov);
                    }
                    if write_failed.load(Ordering::Acquire) {
                        lost = true;
                    }
                    break;
                }
                Wait::Failed | Wait::Timeout => {
                    unsafe {
                        cancel_overlapped(h, &mut ov);
                    }
                    lost = true;
                    break;
                }
            }
        }
        if unsafe { GetOverlappedResult(h, &ov, &mut got, 0) } == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_OPERATION_ABORTED {
                if !closing.load(Ordering::Acquire) || write_failed.load(Ordering::Acquire) {
                    lost = true;
                }
                break;
            }
            lost = true;
            break;
        }
        if got == 0 {
            continue;
        }
        let bytes = buf[..got as usize].to_vec();
        match send_output(
            &runtime,
            &output,
            &mut shutdown_rx,
            || {
                let mut errors = 0u32;
                unsafe { ClearCommError(h, &mut errors, ptr::null_mut()) == 0 }
            },
            FromProgram::Output(bytes),
        ) {
            SendOutcome::Sent => {}
            SendOutcome::Cancelled => break,
            SendOutcome::Disconnected => {
                lost = true;
                break;
            }
        }
    }
    // Wake the writer and drop our port reference BEFORE potentially waiting on `output`, so the
    // handle closes promptly even when the RX queue is full.
    gate.mark_closing();
    closing.store(true, Ordering::Release);
    let _ = shutdown_tx.send(true);
    unsafe {
        SetEvent(close);
    }
    drop(port);
    if (lost || write_failed.load(Ordering::Acquire)) && !*user_close_rx.borrow() {
        let _ = send_output(
            &runtime,
            &output,
            &mut user_close_rx,
            || false,
            FromProgram::Ended(End::Lost(t("Serial port disconnected").into())),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn write_loop(
    port: Arc<OwnedPort>,
    gate: Arc<PortGate>,
    write_event: Arc<OwnedHandle>,
    close_event: Arc<OwnedHandle>,
    mut input: mpsc::Receiver<TxChunk>,
    shutdown_tx: watch::Sender<bool>,
    mut shutdown: watch::Receiver<bool>,
    user_close_tx: watch::Sender<bool>,
    closing: Arc<AtomicBool>,
    write_failed: Arc<AtomicBool>,
) {
    let h = port.raw();
    let event = write_event.raw();
    let close = close_event.raw();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build();
    let Ok(runtime) = runtime else {
        write_failed.store(true, Ordering::Release);
        gate.mark_closing();
        let _ = shutdown_tx.send(true);
        unsafe {
            SetEvent(close);
        }
        return;
    };
    runtime.block_on(async move {
        loop {
            if *shutdown.borrow() {
                break;
            }
            tokio::select! {
                message = input.recv() => match message {
                    Some(mut chunk) => {
                        if !write_all(h, event, close, &mut chunk, &shutdown) {
                            if !*shutdown.borrow() && !closing.load(Ordering::Acquire) {
                                write_failed.store(true, Ordering::Release);
                                gate.mark_closing();
                                let _ = shutdown_tx.send(true);
                                unsafe { SetEvent(close); }
                            }
                            break;
                        }
                    }
                    None => {
                        // The wire was dropped: signal the reader and let both threads close.
                        gate.mark_closing();
                        closing.store(true, Ordering::Release);
                        let _ = user_close_tx.send(true);
                        let _ = shutdown_tx.send(true);
                        unsafe { SetEvent(close); }
                        break;
                    }
                },
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
        drop(input);
    });
    drop(port);
}

fn write_all(
    h: HANDLE,
    event: HANDLE,
    close: HANDLE,
    chunk: &mut TxChunk,
    shutdown: &watch::Receiver<bool>,
) -> bool {
    let mut offset = 0usize;
    while offset < chunk.bytes().len() {
        if *shutdown.borrow() {
            return false;
        }
        let mut ov = overlapped(event);
        let mut written = 0u32;
        let slice = &chunk.bytes()[offset..];
        let len = slice.len().min(u32::MAX as usize) as u32;
        // Overlapped WriteFile takes NULL for lpNumberOfBytesWritten; the count comes from
        // GetOverlappedResult.
        let ok = unsafe { WriteFile(h, slice.as_ptr(), len, ptr::null_mut(), &mut ov) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_OPERATION_ABORTED {
                return false;
            }
            if err != windows_sys::Win32::Foundation::ERROR_IO_PENDING {
                return false;
            }
            match wait_io(event, close, INFINITE) {
                Wait::Ready => {}
                Wait::Closed | Wait::Failed | Wait::Timeout => {
                    unsafe {
                        cancel_overlapped(h, &mut ov);
                    }
                    return false;
                }
            }
        }
        if unsafe { GetOverlappedResult(h, &ov, &mut written, 0) } == 0 {
            return false;
        }
        if written == 0 {
            return false;
        }
        let n = written as usize;
        chunk.release(n);
        offset += n;
    }
    true
}
