mod agents;
mod sessions;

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
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
