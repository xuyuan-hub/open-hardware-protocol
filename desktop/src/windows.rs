use anyhow::{Result, ensure};
use windows::{
    Win32::{
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        },
        UI::{
            Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW, SW_SHOWNORMAL},
        },
    },
    core::{HSTRING, PCWSTR, w},
};

pub const CONNECTION: &str = "Windows GDI";

pub fn admin_task(script: &str) -> Result<()> {
    use windows::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        System::Threading::{GetExitCodeProcess, WaitForSingleObject},
        UI::Shell::SEE_MASK_NOCLOSEPROCESS,
    };
    ensure!(!script.contains('"'));
    let parameters = HSTRING::from(format!("-NoProfile -NonInteractive -Command \"{script}\""));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: w!("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info)?;
        let mut code = 1;
        let ok = WaitForSingleObject(info.hProcess, 120000) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &mut code).is_ok()
            && code == 0;
        CloseHandle(info.hProcess)?;
        ensure!(ok, "startup task");
    }
    Ok(())
}
pub fn open(url: &str) {
    // Open the local panel with the current user’s default browser.
    let address = HSTRING::from(url);
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(address.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let opened = ShellExecuteExW(&mut launch);
        if initialized.is_ok() {
            CoUninitialize();
        }
        if opened.is_err() {
            let message = HSTRING::from(format!(
                "请在本机浏览器中打开以下地址。请勿分享此链接。\n\n{url}"
            ));
            MessageBoxW(None, &message, w!("OHP"), MB_OK | MB_ICONWARNING);
        }
    }
}
pub fn computer() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows".into())
}
