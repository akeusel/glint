//! Service Control Manager glue.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use glint_core::ram_proto::SERVICE_NAME;
use windows_sys::core::PWSTR;
use windows_sys::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, ERROR_FAILED_SERVICE_CONTROLLER_CONNECT, NO_ERROR};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW, SERVICE_ACCEPT_POWEREVENT,
    SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_POWEREVENT,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS,
};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

use crate::ram::Ram;
use crate::sys::{wide, Handle};

/// `PBT_APMRESUMEAUTOMATIC`: the machine woke up.
const PBT_APMRESUMEAUTOMATIC: u32 = 0x12;

static STOP: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static STATUS: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static RESUMED: AtomicBool = AtomicBool::new(false);

/// Runs as a service. Returns `false` when not started by the SCM.
pub fn dispatch() -> bool {
    let name = wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: name.as_ptr() as PWSTR, lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: null_mut(), lpServiceProc: None },
    ];
    // SAFETY: the table and the name outlive the dispatcher, which returns
    // only once the service has stopped.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_FAILED_SERVICE_CONTROLLER_CONNECT as i32) {
            return false;
        }
        log!("service dispatcher failed: {e}");
    }
    true
}

fn set_state(state: SERVICE_STATUS_CURRENT_STATE, exit_code: u32) {
    let accepted = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_POWEREVENT
    } else {
        0
    };
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: if state == SERVICE_RUNNING || state == SERVICE_STOPPED { 0 } else { 3000 },
    };
    // SAFETY: the status handle comes from RegisterServiceCtrlHandlerExW.
    unsafe { SetServiceStatus(STATUS.load(Ordering::Acquire), &status) };
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    crate::log::to_file();
    let name = wide(SERVICE_NAME);
    // SAFETY: valid name and handler; no context pointer.
    let status = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), null()) };
    if status.is_null() {
        log!("RegisterServiceCtrlHandlerEx failed: {}", std::io::Error::last_os_error());
        return;
    }
    STATUS.store(status, Ordering::Release);
    set_state(SERVICE_START_PENDING, NO_ERROR);
    // SAFETY: manual-reset, unnamed event.
    let stop = Handle(unsafe { CreateEventW(null(), 1, 0, null()) });
    if stop.0.is_null() {
        log!("CreateEventW failed: {}", std::io::Error::last_os_error());
        set_state(SERVICE_STOPPED, 1);
        return;
    }
    STOP.store(stop.0, Ordering::Release);
    set_state(SERVICE_RUNNING, NO_ERROR);
    log!("started (glint-ramd {})", env!("CARGO_PKG_VERSION"));

    let mut ram = Ram::new(Box::new(crate::bus::open));
    let res = crate::server::serve(&mut ram, stop.0, |ram| {
        if RESUMED.swap(false, Ordering::AcqRel) {
            ram.on_resume();
        }
    });
    if let Err(e) = &res {
        log!("pipe server failed: {e}");
    }
    log!("stopped");
    STOP.store(null_mut(), Ordering::Release);
    drop(ram); // closes PawnIO before reporting the stop
    set_state(SERVICE_STOPPED, res.map_or(1, |()| NO_ERROR));
    drop(stop);
}

unsafe extern "system" fn control(code: u32, event: u32, _data: *mut c_void, _ctx: *mut c_void) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            set_state(SERVICE_STOP_PENDING, NO_ERROR);
            let stop = STOP.load(Ordering::Acquire);
            if !stop.is_null() {
                // SAFETY: the event lives until service_main clears STOP.
                unsafe { SetEvent(stop) };
            }
            NO_ERROR
        }
        SERVICE_CONTROL_POWEREVENT => {
            if event == PBT_APMRESUMEAUTOMATIC {
                RESUMED.store(true, Ordering::Release);
            }
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}
