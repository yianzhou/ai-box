mod agents;
mod sessions;

#[cfg(target_os = "macos")]
use tauri::Manager;

/// Opens a file (or directory) with the system default application.
/// Used by the "Agent 详情" view so config files can be opened directly.
#[tauri::command]
fn open_path(path: String) -> Result<(), String> {
    let target = std::path::PathBuf::from(path.trim());
    if target.as_os_str().is_empty() {
        return Err("路径为空".to_string());
    }
    if !target.exists() {
        return Err(format!("路径不存在：{}", target.display()));
    }
    tauri_plugin_opener::open_path(&target, None::<&str>).map_err(|err| err.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(sessions::SessionSourceCache::default())
        .invoke_handler(tauri::generate_handler![
            agents::detect_agents,
            agents::inspect_project_config,
            open_path,
            sessions::list_agent_sessions,
            sessions::get_session_detail
        ])
        // macOS: Cmd+W / 红灯关闭窗口时只隐藏窗口，不销毁，避免最后一个窗口关闭后程序退出。
        // Cmd+Q 走系统 Quit 菜单（terminate:），不经过 CloseRequested，所以仍能正常退出。
        .on_window_event(|window, event| {
            #[cfg(target_os = "macos")]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (window, event);
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            // macOS: 窗口隐藏后点击 Dock 图标，重新显示并聚焦主窗口
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } = event
            {
                if !has_visible_windows {
                    if let Some(window) = app_handle.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app_handle, event);
        });
}
