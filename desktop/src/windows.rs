use anyhow::{Result, ensure};
use ohp_discovery::Device;
use windows::{
    Data::Pdf::*,
    Graphics::Imaging::*,
    Storage::Streams::*,
    Win32::{
        Graphics::Gdi::*,
        Storage::Xps::*,
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            WinRT::*,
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

struct Context(HDC);
impl Drop for Context {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}
fn context(device: &Device, width: f64, height: f64) -> Result<(Context, i32, i32)> {
    let q: Vec<_> = device.queue.encode_utf16().chain([0]).collect();
    unsafe {
        let dc = Context(CreateDCW(
            w!("WINSPOOL"),
            PCWSTR(q.as_ptr()),
            PCWSTR::null(),
            None,
        ));
        ensure!(!dc.0.is_invalid());
        let x = GetDeviceCaps(dc.0, PHYSICALWIDTH);
        let y = GetDeviceCaps(dc.0, PHYSICALHEIGHT);
        let dx = GetDeviceCaps(dc.0, LOGPIXELSX);
        let dy = GetDeviceCaps(dc.0, LOGPIXELSY);
        ensure!(
            dx > 0
                && dy > 0
                && x > 0
                && y > 0
                && (x as f64 * 25.4 / dx as f64 - width).abs() <= 0.6
                && (y as f64 * 25.4 / dy as f64 - height).abs() <= 0.6
                && (x as i64 * y as i64) <= 32_000_000
        );
        Ok((dc, x, y))
    }
}
pub fn paper_ok(device: &Device, w: f64, h: f64) -> bool {
    context(device, w, h).is_ok()
}

pub fn print(device: &Device, pdf: &[u8], rid: &str, width: f64, height: f64) -> Result<u32> {
    struct Runtime;
    impl Drop for Runtime {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let _runtime = Runtime;
    let (dc, x, y) = context(device, width, height)?;
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
    writer.WriteBytes(pdf)?;
    ensure!(writer.StoreAsync()?.get()? as usize == pdf.len());
    writer.DetachStream()?;
    stream.Seek(0)?;
    let doc = PdfDocument::LoadFromStreamAsync(&stream)?.get()?;
    let count = doc.PageCount()?;
    ensure!((1..=22000).contains(&count));
    let title: Vec<_> = format!("OHP {rid}").encode_utf16().chain([0]).collect();
    let info = DOCINFOW {
        cbSize: std::mem::size_of::<DOCINFOW>() as i32,
        lpszDocName: PCWSTR(title.as_ptr()),
        ..Default::default()
    };
    let spool = unsafe { StartDocW(dc.0, &info) };
    ensure!(spool > 0);
    let submit = || -> Result<()> {
        for i in 0..count {
            let page = doc.GetPage(i)?;
            let options = PdfPageRenderOptions::new()?;
            options.SetDestinationWidth(x as u32)?;
            options.SetDestinationHeight(y as u32)?;
            let image = InMemoryRandomAccessStream::new()?;
            page.RenderWithOptionsToStreamAsync(&image, &options)?
                .get()?;
            page.Close()?;
            image.Seek(0)?;
            let decoder = BitmapDecoder::CreateAsync(&image)?.get()?;
            ensure!(decoder.PixelWidth()? == x as u32 && decoder.PixelHeight()? == y as u32);
            let pixels = decoder
                .GetPixelDataTransformedAsync(
                    BitmapPixelFormat::Bgra8,
                    BitmapAlphaMode::Ignore,
                    &BitmapTransform::new()?,
                    ExifOrientationMode::IgnoreExifOrientation,
                    ColorManagementMode::DoNotColorManage,
                )?
                .get()?
                .DetachPixelData()?;
            ensure!(pixels.len() == (x * y * 4) as usize);
            let bmp = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: x,
                    biHeight: -y,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            unsafe {
                ensure!(StartPage(dc.0) > 0);
                let lines = StretchDIBits(
                    dc.0,
                    -GetDeviceCaps(dc.0, PHYSICALOFFSETX),
                    -GetDeviceCaps(dc.0, PHYSICALOFFSETY),
                    x,
                    y,
                    0,
                    0,
                    x,
                    y,
                    Some(pixels.as_ptr().cast()),
                    &bmp,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
                ensure!(lines > 0 && EndPage(dc.0) > 0);
            }
        }
        unsafe { ensure!(EndDoc(dc.0) > 0) };
        Ok(())
    };
    if let Err(err) = submit() {
        unsafe { AbortDoc(dc.0) };
        return Err(err);
    }
    Ok(spool as u32)
}
