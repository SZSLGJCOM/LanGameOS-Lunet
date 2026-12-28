// Tauri needs the same command identifiers for runtime dispatch and build-time permissions.
macro_rules! host_commands {
    ($mode:ident) => {
        $crate::command_list::host_commands!(@$mode
            snapshot_get,
            update_info,
            update_check,
            update_install,
            update_cancel,
            clients_list,
            steam_games_list,
            steam_game_allow,
            pairing_approve,
            pairing_reject,
            pairing_copy,
            folder_open,
            session_disconnect,
            device_revoke,
            settings_get,
            settings_set,
            settings_migrate,
            autostart_set,
            host_start,
            host_restart,
            host_stop,
            diag_tail_log,
            window_open_approval,
        )
    };
    (@names $($name:ident),+ $(,)?) => {
        &[$(stringify!($name)),+]
    };
    (@dispatch $($name:ident),+ $(,)?) => {
        tauri::generate_handler![$(crate::commands::$name),+]
    };
}
pub(crate) use host_commands;
