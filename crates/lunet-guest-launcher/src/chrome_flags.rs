//! Merge Chromium/CEF `--enable-features` / `--disable-features` lists.
//!
//! Steam and the webhelper shim may each add these flags. Chromium keeps one
//! effective list; a second `--enable-features=` can override Steam's own
//! features (the LUNET_EXP_CEF_ANGLE_VULKAN append path hit this). Callers
//! collapse every occurrence into a single flag of each kind, then union
//! Lunet additions (order-preserving, first wins).

/// True for `1` / `true` / `yes` / `on` (any case, trimmed).
pub fn env_flag_on(raw: Option<&str>) -> bool {
    raw.map(str::trim).is_some_and(|v| {
        v.eq_ignore_ascii_case("1")
            || v.eq_ignore_ascii_case("true")
            || v.eq_ignore_ascii_case("yes")
            || v.eq_ignore_ascii_case("on")
    })
}

/// CEF GPU is wanted when the opt-out file or `LUNET_STEAM_CEF_GPU` is on,
/// unless the failed marker is present (CSF / DEVICE LOST fallback).
pub fn cef_gpu_wanted(opt_out_file: bool, failed_file: bool, env_raw: Option<&str>) -> bool {
    !failed_file && (opt_out_file || env_flag_on(env_raw))
}

/// Order-preserving union of comma-separated Chromium feature names.
pub fn merge_feature_csv(existing: &str, add: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for part in existing.split(',').chain(add.split(',')) {
        let tok = part.trim();
        if tok.is_empty() {
            continue;
        }
        if !out.iter().any(|s| s == tok) {
            out.push(tok.to_owned());
        }
    }
    out.join(",")
}

/// Rewrite argv so `--enable-features` / `--disable-features` appear at most
/// once each (`--flag=csv` or `--flag` + next token). `add_enable` / `add_disable`
/// are merged into those lists. Other tokens keep their relative order; the
/// collapsed feature flags are appended after the last non-feature token so
/// Chromium sees a single effective list.
pub fn merge_chrome_feature_args(
    argv: &[String],
    add_enable: &str,
    add_disable: &str,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(argv.len() + 2);
    let mut enable = String::new();
    let mut disable = String::new();
    let mut i = 0;
    while i < argv.len() {
        let a = &argv[i];
        if let Some(rest) = a.strip_prefix("--enable-features=") {
            enable = merge_feature_csv(&enable, rest);
            i += 1;
            continue;
        }
        if let Some(rest) = a.strip_prefix("--disable-features=") {
            disable = merge_feature_csv(&disable, rest);
            i += 1;
            continue;
        }
        if a == "--enable-features"
            && let Some(next) = argv.get(i + 1)
        {
            enable = merge_feature_csv(&enable, next);
            i += 2;
            continue;
        }
        if a == "--disable-features"
            && let Some(next) = argv.get(i + 1)
        {
            disable = merge_feature_csv(&disable, next);
            i += 2;
            continue;
        }
        out.push(a.clone());
        i += 1;
    }
    enable = merge_feature_csv(&enable, add_enable);
    disable = merge_feature_csv(&disable, add_disable);
    if !enable.is_empty() {
        out.push(format!("--enable-features={enable}"));
    }
    if !disable.is_empty() {
        out.push(format!("--disable-features={disable}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn env_and_gpu_gate() {
        assert!(!env_flag_on(None));
        assert!(!env_flag_on(Some("")));
        assert!(env_flag_on(Some(" 1 ")));
        assert!(env_flag_on(Some("TRUE")));
        assert!(!cef_gpu_wanted(false, false, None));
        assert!(cef_gpu_wanted(true, false, None));
        assert!(cef_gpu_wanted(false, false, Some("1")));
        assert!(!cef_gpu_wanted(true, true, Some("1")));
        assert!(!cef_gpu_wanted(false, true, Some("1")));
    }

    #[test]
    fn csv_union_is_stable_and_deduped() {
        assert_eq!(merge_feature_csv("Foo,Bar", "Bar,Vulkan"), "Foo,Bar,Vulkan");
        assert_eq!(merge_feature_csv("  Foo , ", ""), "Foo");
        assert_eq!(merge_feature_csv("", "Vulkan"), "Vulkan");
    }

    #[test]
    fn argv_merge_does_not_leave_a_second_enable_features() {
        let in_argv = s(&[
            "./steamwebhelper",
            "--type=gpu-process",
            "--enable-features=UseOzonePlatform,Foo",
            "--ozone-platform=wayland",
            "--disable-features=Bar",
        ]);
        let out = merge_chrome_feature_args(&in_argv, "Vulkan,Foo", "");
        assert_eq!(
            out,
            s(&[
                "./steamwebhelper",
                "--type=gpu-process",
                "--ozone-platform=wayland",
                "--enable-features=UseOzonePlatform,Foo,Vulkan",
                "--disable-features=Bar",
            ])
        );
        assert_eq!(
            out.iter().filter(|a| a.starts_with("--enable-features")).count(),
            1
        );
    }

    #[test]
    fn argv_merge_accepts_split_flag_form() {
        let out = merge_chrome_feature_args(
            &s(&["--enable-features", "A", "--disable-features", "B"]),
            "C",
            "D",
        );
        assert_eq!(
            out,
            s(&["--enable-features=A,C", "--disable-features=B,D"])
        );
    }
}
