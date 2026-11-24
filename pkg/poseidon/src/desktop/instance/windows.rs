use std::ffi::OsStr;
use std::io::Error;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use tokio::sync::mpsc;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW,
    GWLP_USERDATA, GetWindowLongPtrW, GetWindowThreadProcessId, RegisterClassW, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
    SetWindowLongPtrW, WM_APP, WM_CREATE, WNDCLASSW,
};

use super::{DesktopAction, LaunchKind, instance_name};
use hades::utils::error::YachError;

const ACTIVATE: u32 = WM_APP + 41;

struct Activation {
    actions: mpsc::Sender<DesktopAction>,
    desktop: bool,
}

pub(crate) struct Instance {
    mutex: HANDLE,
    window: HWND,
    activation: Box<Activation>,
}

impl Instance {
    pub(crate) async fn claim(
        data_dir: &Path,
        kind: LaunchKind,
        actions: mpsc::Sender<DesktopAction>,
    ) -> Result<Option<Self>, YachError> {
        let name = instance_name(data_dir);
        #[expect(
            clippy::disallowed_macros,
            reason = "Windows mutex names are stable machine identifiers"
        )]
        let mutex_name = wide(&format!("Local\\{name}"));
        let class_name = wide(&name);
        // The strings are NUL-terminated and remain alive for each native call.
        let mutex = unsafe { CreateMutexW(null(), 0, mutex_name.as_ptr()) };
        if mutex.is_null() {
            return Err(Error::last_os_error().into());
        }
        let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let mut instance = Self {
            mutex,
            window: null_mut(),
            activation: Box::new(Activation {
                actions,
                desktop: kind != LaunchKind::Command,
            }),
        };
        if exists {
            if kind == LaunchKind::Command {
                return Err(YachError::AlreadyRunning);
            }
            if kind == LaunchKind::Window {
                let window = unsafe { FindWindowW(class_name.as_ptr(), class_name.as_ptr()) };
                if window.is_null() {
                    return Err(YachError::AlreadyRunning);
                }
                let mut process_id = 0;
                unsafe {
                    GetWindowThreadProcessId(window, &mut process_id);
                    AllowSetForegroundWindow(process_id);
                }
                let mut accepted = 0;
                let sent =
                    unsafe { SendMessageTimeoutW(window, ACTIVATE, 0, 0, SMTO_ABORTIFHUNG, 3000, &mut accepted) };
                if sent == 0 || accepted != 1 {
                    return Err(YachError::AlreadyRunning);
                }
            }
            return Ok(None);
        }
        // Zero is valid for all WNDCLASSW fields; the callback and instance are supplied below.
        let mut class: WNDCLASSW = unsafe { std::mem::zeroed() };
        class.hInstance = unsafe { GetModuleHandleW(null()) };
        class.lpszClassName = class_name.as_ptr();
        class.lpfnWndProc = Some(window_proc);
        if unsafe { RegisterClassW(&class) } == 0 {
            return Err(Error::last_os_error().into());
        }
        let activation = instance.activation.as_mut() as *mut Activation;
        // The instance keeps this allocation alive until after DestroyWindow.
        instance.window = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                class.hInstance,
                activation.cast(),
            )
        };
        if instance.window.is_null() {
            return Err(Error::last_os_error().into());
        }
        Ok(Some(instance))
    }

    pub(crate) async fn close(self) -> Result<(), YachError> {
        Ok(())
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // Both handles were created on this thread and are owned solely by this instance.
        unsafe {
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
            CloseHandle(self.mutex);
        }
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_CREATE => {
            // Windows supplies CREATESTRUCTW during synchronous window creation.
            let create = unsafe { &*(lparam as *const CREATESTRUCTW) };
            unsafe {
                SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
            }
            0
        }
        ACTIVATE => {
            let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *const Activation;
            if state.is_null() {
                return 0;
            }
            // The instance owns this allocation until after DestroyWindow on this same thread.
            let state = unsafe { &*state };
            if state.desktop && state.actions.try_send(DesktopAction::Open).is_ok() {
                1
            } else {
                0
            }
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value).encode_wide().chain(Some(0)).collect()
}
