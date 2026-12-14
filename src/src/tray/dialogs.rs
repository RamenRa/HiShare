use crate::ui::text::wide;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::{alert, device_name, log_line, message_box, notify, set_dest};

pub fn open_or_pick_dest(owner: HWND) {
    let dest = crate::config::current();
    if dest.is_dir() {
        let text = dest.display().to_string();
        unsafe { open_folder(&text) };
        return;
    }
    log_line(&format!("接收目录不存在：{}，弹选择框", dest.display()));
    unsafe {
        let _ = windows_sys::Win32::System::Com::CoInitializeEx(
            std::ptr::null(),
            windows_sys::Win32::System::Com::COINIT_APARTMENTTHREADED as u32,
        );
        let Some(path) = pick_folder(owner) else {
            log_line("用户取消了重新选择接收目录");
            return;
        };
        let text = path.display().to_string();
        if let Err(e) = crate::config::set_dest(&path) {
            log_line(&format!("保存接收目录失败: {e}"));
        }
        if let Err(e) = std::fs::create_dir_all(&path) {
            log_line(&format!("创建接收目录失败: {e}"));
        }
        set_dest(&text);
        notify("接收目录已更新", &text);
        log_line(&format!("接收目录 -> {text}（原目录不存在）"));
        open_folder(&text);
    }
}

pub fn send_clipboard_now(owner: HWND) {
    let targets = crate::peers::selected();
    if targets.is_empty() {
        let hint = if crate::peers::wanted().is_empty() {
            "右键托盘图标 →「发送目标」里勾一台或多台，再发剪贴板。"
        } else {
            "勾着的设备当前都离线（15 秒没回发现包）。\n\
             在手机上打开「华为分享」并保持亮屏，它会自动回到目标里。"
        };
        alert("没有可用的发送目标", hint);
        return;
    }
    send_clipboard_targets(owner, targets, "正在发送剪贴板");
}

pub fn send_clipboard_all_online(owner: HWND) {
    let targets: Vec<_> = crate::peers::all_peers()
        .into_iter()
        .filter(crate::peers::online)
        .collect();
    if targets.is_empty() {
        alert(
            "没有在线设备",
            "设备上线并开启华为分享后，右键即可群发剪贴板内容。",
        );
        return;
    }
    send_clipboard_targets(owner, targets, "正在群发剪贴板");
}

pub fn send_clipboard_to(owner: HWND, peer: crate::peers::PeerInfo) {
    send_clipboard_targets(owner, vec![peer], "正在发送剪贴板");
}

fn send_clipboard_targets(owner: HWND, targets: Vec<crate::peers::PeerInfo>, title: &str) {
    unsafe {
        let Some(text) = crate::clipboard::read_text() else {
            message_box(
                owner,
                "剪贴板里没有文本。图片和文件请用「发送文件到手机」。",
                MB_OK | MB_ICONINFORMATION,
            );
            return;
        };
        let summary = crate::clipboard::preview(&text, 24);
        let mut started = 0usize;
        let mut first_error = None;
        let mut huawei_path = None;
        for peer in targets {
            let result = if peer.protocol == crate::peers::PeerProtocol::LocalSend {
                crate::dispatch::send_text_to(peer, text.clone(), device_name())
            } else {
                let path = match huawei_path.clone() {
                    Some(path) => path,
                    None => match crate::clipboard::write_temp(&text) {
                        Ok(path) => {
                            huawei_path = Some(path.clone());
                            path
                        }
                        Err(e) => {
                            first_error = Some(format!("写入临时文件失败：{e}"));
                            continue;
                        }
                    },
                };
                crate::dispatch::send_to(peer, vec![path], device_name())
            };
            match result {
                Ok(_) => started += 1,
                Err(e) if first_error.is_none() => first_error = Some(e),
                Err(_) => {}
            }
        }
        if started > 0 {
            notify(title, &summary);
        } else if let Some(e) = first_error {
            message_box(owner, &e, MB_OK | MB_ICONWARNING);
        }
    }
}

pub(super) unsafe fn open_folder(dest: &str) {
    if dest.is_empty() {
        return;
    }
    let op = wide("open");
    let path = wide(dest);
    ShellExecuteW(
        std::ptr::null_mut(),
        op.as_ptr(),
        path.as_ptr(),
        std::ptr::null(),
        std::ptr::null(),
        1,
    );
}

pub(super) unsafe fn open_file(path: &str) {
    if path.is_empty() {
        return;
    }
    let op = wide("open");
    let wide_path = wide(path);
    let r = ShellExecuteW(
        std::ptr::null_mut(),
        op.as_ptr(),
        wide_path.as_ptr(),
        std::ptr::null(),
        std::ptr::null(),
        1,
    ) as isize;
    if r > 32 {
        return;
    }
    let notepad = wide("notepad.exe");
    ShellExecuteW(
        std::ptr::null_mut(),
        notepad.as_ptr(),
        wide_path.as_ptr(),
        std::ptr::null(),
        std::ptr::null(),
        1,
    );
}

unsafe fn pick_folder(owner: HWND) -> Option<std::path::PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        SHBrowseForFolderW, SHGetPathFromIDListW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS,
        BROWSEINFOW,
    };

    let mut display = [0u16; 260];
    let title = wide("选择接收文件夹");
    let mut info = BROWSEINFOW {
        hwndOwner: owner,
        pidlRoot: std::ptr::null_mut(),
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: None,
        lParam: 0,
        iImage: 0,
    };

    let pidl = SHBrowseForFolderW(&mut info);
    if pidl.is_null() {
        return None;
    }
    let mut buffer = [0u16; 1024];
    let ok = SHGetPathFromIDListW(pidl, buffer.as_mut_ptr());
    CoTaskMemFree(pidl as *const core::ffi::c_void);
    if ok == 0 {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(std::path::PathBuf::from(String::from_utf16_lossy(
        &buffer[..len],
    )))
}

pub(super) unsafe fn choose_dir(owner: HWND) {
    let Some(path) = pick_folder(owner) else {
        return;
    };
    let text = path.display().to_string();
    if let Err(e) = crate::config::set_dest(&path) {
        log_line(&format!("保存接收目录失败: {e}"));
    }
    let _ = std::fs::create_dir_all(&path);
    set_dest(&text);
    notify("接收目录已更新", &text);
    log_line(&format!("接收目录 -> {text}"));
}

pub(super) unsafe fn send_clipboard(owner: HWND, peer: crate::peers::PeerInfo) {
    send_clipboard_targets(owner, vec![peer], "正在发送剪贴板");
}

pub(super) unsafe fn pick_files(owner: HWND) -> Vec<PathBuf> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let mut buffer = vec![0u16; 64 * 1024];
    let filter: Vec<u16> =
        "所有文件\0*.*\0图片\0*.jpg;*.jpeg;*.png;*.gif;*.webp;*.bmp\0视频\0*.mp4;*.mov;*.mkv\0\0"
            .encode_utf16()
            .collect();
    let title = wide("选择要发送的文件");
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = buffer.as_mut_ptr();
    ofn.nMaxFile = buffer.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_ALLOWMULTISELECT
        | OFN_EXPLORER
        | OFN_FILEMUSTEXIST
        | OFN_PATHMUSTEXIST
        | OFN_NOCHANGEDIR;
    if GetOpenFileNameW(&mut ofn) == 0 {
        return Vec::new();
    }
    parse_multi(&buffer)
}

fn parse_multi(buffer: &[u16]) -> Vec<PathBuf> {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(0);
    let first = String::from_utf16_lossy(&buffer[..end]);
    let rest = &buffer[(end + 1).min(buffer.len())..];
    if rest.first().copied().unwrap_or(0) == 0 {
        return if first.is_empty() {
            Vec::new()
        } else {
            vec![PathBuf::from(first)]
        };
    }
    let dir = Path::new(&first);
    let mut names = Vec::new();
    let mut index = 0usize;
    while index < rest.len() && rest[index] != 0 {
        let len = rest[index..].iter().position(|&c| c == 0).unwrap_or(0);
        if len == 0 {
            break;
        }
        names.push(String::from_utf16_lossy(&rest[index..index + len]));
        index += len + 1;
    }
    names.into_iter().map(|name| dir.join(name)).collect()
}
