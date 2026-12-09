// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Security regression tests for the GitHub Releases auto-updater:
//! URL allowlist hardening (SSRF, HTTP downgrade, port/userinfo/traversal),
//! SemVer 2.0.0 comparison, offline mode isolation, and mandatory SHA-256 checks.

#[path = "../../flac-verifier-core/tests/common/mod.rs"]
mod common;

use flac_verifier_desktop::updater::{
    build_powershell_launch_script, check_for_update, compute_file_sha256, is_newer_version,
    launch_installer, parse_semver, validate_release_page_url, validate_release_url,
    validate_sha256_hex, windows_installer_filename, windows_portable_filename, APP_VERSION,
    GITHUB_API_LATEST_URL, INNO_SILENT_UPDATE_ARGS, LATEST_JSON_URL, RELEASES_BASE_URL,
};

use common::TempTestDir;

#[test]
fn url_allowlist_blocks_ssrf_http_ports_userinfo_traversal_and_foreign_repos() {
    // Valid official URLs
    assert!(validate_release_url(LATEST_JSON_URL).is_ok());
    assert!(validate_release_url(GITHUB_API_LATEST_URL).is_ok());
    assert!(validate_release_url(
        "https://objects.githubusercontent.com/github-production-release-asset/12345/setup.exe"
    )
    .is_ok());
    assert!(validate_release_url(
        "https://release-assets.githubusercontent.com/assets/FLAC_Verifier_Setup.exe"
    )
    .is_ok());
    assert!(validate_release_page_url(RELEASES_BASE_URL).is_ok());
    assert!(validate_release_page_url(
        "https://github.com/FraysKosher/flac-verifier/releases/tag/v4.0.1"
    )
    .is_ok());

    // Hostile URLs that MUST be rejected
    let hostile_urls = [
        // HTTP plaintext downgrade
        "http://github.com/FraysKosher/flac-verifier/releases/latest/download/latest.json",
        // Non-HTTPS schemes
        "file:///C:/Windows/System32/calc.exe",
        "javascript:alert(1)",
        // Untrusted / attacker domains & suffix spoofing
        "https://evil.example/FraysKosher/flac-verifier/releases/latest.json",
        "https://github.com.evil.example/FraysKosher/flac-verifier/releases/latest.json",
        "https://127.0.0.1/FraysKosher/flac-verifier/releases/latest.json",
        "https://169.254.169.254/latest/meta-data/",
        // Embedded credentials / userinfo `@` host confusion
        "https://github.com@evil.example/FraysKosher/flac-verifier/releases/latest.json",
        "https://user:pass@github.com/FraysKosher/flac-verifier/releases/latest.json",
        // Non-443 ports
        "https://github.com:8443/FraysKosher/flac-verifier/releases/latest.json",
        "https://github.com:80/FraysKosher/flac-verifier/releases/latest.json",
        // Path traversal (literal & percent-encoded)
        "https://github.com/FraysKosher/flac-verifier/../../attacker/repo/releases/latest.json",
        "https://github.com/FraysKosher/flac-verifier/%2e%2e/attacker/repo/setup.exe",
        "https://github.com/FraysKosher/flac-verifier/%2f..%5cevil",
        // Different GitHub repo / arbitrary API endpoint
        "https://github.com/attacker/flac-verifier/releases/latest/download/latest.json",
        "https://api.github.com/repos/attacker/flac-verifier/releases/latest",
        // Control chars / fragments / backslashes
        "https://github.com/FraysKosher/flac-verifier/releases/latest\r\nHost: evil",
        "https://github.com/FraysKosher/flac-verifier/releases#frag",
        r"https://github.com\FraysKosher\flac-verifier",
    ];

    for url in hostile_urls {
        assert!(
            validate_release_url(url).is_err(),
            "validate_release_url MUST reject hostile URL: {url}"
        );
    }

    // `validate_release_page_url` must reject even valid CDN download hosts and API endpoints
    for non_page in [
        GITHUB_API_LATEST_URL,
        "https://objects.githubusercontent.com/asset/setup.exe",
        "https://github.com/FraysKosher/flac-verifier/issues",
        "https://github.com/FraysKosher/flac-verifier/blob/main/README.md",
    ] {
        assert!(
            validate_release_page_url(non_page).is_err(),
            "validate_release_page_url MUST reject non-releases URL: {non_page}"
        );
    }
}

#[test]
fn semver_ordering_build_metadata_and_prereleases() {
    assert!(parse_semver("4.0.0").is_ok());
    assert!(parse_semver("v4.0.1-rc.1+build42").is_ok());
    assert!(parse_semver("not-a-version").is_err());
    assert!(parse_semver("4.0.0.1").is_err());

    assert!(is_newer_version("4.0.0", "3.0.2"));
    assert!(is_newer_version("4.0.0", "3.0.2+rust"));
    assert!(is_newer_version("4.0.1", "4.0.0"));
    assert!(is_newer_version("4.0.0", "4.0.0-rc.1"));
    assert!(!is_newer_version("4.0.0-rc.1", "4.0.0"));
    assert!(!is_newer_version("4.0.0+build99", "4.0.0"));
    assert!(!is_newer_version("3.0.2", "4.0.0"));
}

#[test]
fn offline_mode_skips_network_completely() {
    let res = check_for_update("4.0.0", true, Some(false));
    assert_eq!(res["ok"], true);
    assert_eq!(res["available"], false);
    assert_eq!(res["reason"], "offline_mode");
}

#[test]
fn launch_installer_enforces_mandatory_valid_and_matching_sha256() {
    let dir = TempTestDir::new("upd_sha");
    let fake_exe = dir.write_file("FLAC_Verifier_Setup.exe", b"MZ-not-a-real-installer");
    let actual_sha = compute_file_sha256(&fake_exe).expect("compute sha256");
    assert_eq!(actual_sha.len(), 64);

    // Invalid / empty SHA-256 digests are rejected before touching the file
    assert!(validate_sha256_hex("").is_err());
    assert!(validate_sha256_hex("zzzz").is_err());
    assert!(validate_sha256_hex(&actual_sha).is_ok());

    let r_empty = launch_installer(&fake_exe.to_string_lossy(), "", None);
    assert_eq!(r_empty["ok"], false);

    let r_bad_hex = launch_installer(&fake_exe.to_string_lossy(), "not-a-sha256", None);
    assert_eq!(r_bad_hex["ok"], false);

    // Valid 64-hex SHA-256 that does NOT match file contents must fail
    let wrong_sha = "0".repeat(64);
    assert_ne!(wrong_sha, actual_sha);
    let r_mismatch = launch_installer(&fake_exe.to_string_lossy(), &wrong_sha, None);
    assert_eq!(
        r_mismatch["ok"], false,
        "mismatched SHA-256 must refuse to launch installer: {r_mismatch}"
    );

    // Nonexistent installer path must fail cleanly even with a valid SHA-256
    let missing = dir.path().join("missing_setup.exe");
    let r_missing = launch_installer(&missing.to_string_lossy(), &actual_sha, None);
    assert_eq!(r_missing["ok"], false);
}

#[cfg(windows)]
#[test]
fn windows_powershell_launcher_executes_script_with_spaces_in_path() {
    use std::fs;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    use flac_verifier_desktop::updater::POWERSHELL_LAUNCHER_CREATION_FLAGS;

    // Guard against reintroducing `DETACHED_PROCESS` (0x0000_0008), which
    // conflicts with `CREATE_NO_WINDOW` and causes PowerShell 5.1 ConsoleHost
    // to exit silently with code 0 before executing `-Command`.
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    assert_eq!(
        POWERSHELL_LAUNCHER_CREATION_FLAGS & DETACHED_PROCESS,
        0,
        "POWERSHELL_LAUNCHER_CREATION_FLAGS must never include DETACHED_PROCESS"
    );
    assert_eq!(
        POWERSHELL_LAUNCHER_CREATION_FLAGS,
        CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
    );

    // Stage a dummy payload inside a directory whose name contains spaces
    // (simulating user profiles like `C:\Users\Jane Doe\AppData\Local\...`).
    let dir = TempTestDir::new("upd_ps_space");
    let spaced_dir = dir.path().join("fv_upd space test");
    fs::create_dir_all(&spaced_dir).expect("create spaced temp dir");
    let fake_installer = spaced_dir.join("FLAC_Verifier_Setup_4.0.1-win64.exe");
    fs::write(&fake_installer, b"verified-installer-payload-v4.0.1").expect("write payload");
    let expected_sha = compute_file_sha256(&fake_installer).expect("compute payload sha256");
    let marker = spaced_dir.join("ps_executed.marker");
    let err_log = spaced_dir.join("ps_error.log");

    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let ps_exe = format!(r"{sys_root}\System32\WindowsPowerShell\v1.0\powershell.exe");

    // Mirrors the production `build_powershell_launch_script` flow: env-var path
    // handoff (zero quoting interpolation), pure .NET SHA-256 verification
    // (immune to `PSModulePath` / ExecutionPolicy), and writing a marker file in
    // the spaced folder to prove `-Command` actually ran.
    let script = "\
        try { \
          $ErrorActionPreference = 'Stop'; \
          Wait-Process -Id 999999 -Timeout 1 -ErrorAction SilentlyContinue; \
          Start-Sleep -Milliseconds 50; \
          $p = $env:FV_UPD_PATH; \
          $exp = $env:FV_UPD_SHA; \
          $out = $env:FV_TEST_MARKER; \
          if ([string]::IsNullOrEmpty($p) -or [string]::IsNullOrEmpty($exp) -or [string]::IsNullOrEmpty($out)) { exit 1 }; \
          $fs = [System.IO.File]::OpenRead($p); \
          try { $sha = [System.Security.Cryptography.SHA256]::Create(); \
            try { $got = ([System.BitConverter]::ToString($sha.ComputeHash($fs))).Replace('-','').ToLowerInvariant() } \
            finally { $sha.Dispose() } } \
          finally { $fs.Dispose() }; \
          if ($got -ne $exp) { exit 2 }; \
          [System.IO.File]::WriteAllText($out, $got) \
        } catch { \
          [System.IO.File]::WriteAllText($env:FV_TEST_ERR, $_.Exception.ToString()); \
          exit 99 \
        }";

    let status = Command::new(&ps_exe)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ])
        .env_remove("PSModulePath")
        .env("FV_UPD_PATH", &fake_installer)
        .env("FV_UPD_SHA", &expected_sha)
        .env("FV_TEST_MARKER", &marker)
        .env("FV_TEST_ERR", &err_log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(POWERSHELL_LAUNCHER_CREATION_FLAGS)
        .status()
        .expect("spawn powershell.exe with production updater flags");

    let diag_err = fs::read_to_string(&err_log).unwrap_or_default();
    assert!(
        status.success(),
        "powershell.exe exited unsuccessfully: {status}; error_log={diag_err}"
    );
    assert!(
        marker.is_file(),
        "PowerShell script exited without executing `-Command` (marker missing at {}); error_log={diag_err}",
        marker.display()
    );
    let written = fs::read_to_string(&marker).expect("read marker");
    assert_eq!(written, expected_sha);
}

#[test]
fn installer_autorelaunch_and_release_contract_alignment() {
    use std::fs;
    use std::path::Path;

    assert!(
        INNO_SILENT_UPDATE_ARGS.contains(&"/AUTORELAUNCH"),
        "INNO_SILENT_UPDATE_ARGS must pass /AUTORELAUNCH: {INNO_SILENT_UPDATE_ARGS:?}"
    );
    let ps_script = build_powershell_launch_script(4242);
    assert!(
        ps_script.contains("'/AUTORELAUNCH'"),
        "PowerShell launcher script must pass '/AUTORELAUNCH': {ps_script}"
    );
    assert!(
        ps_script.contains(
            "@('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/CLOSEAPPLICATIONS','/SP-','/AUTORELAUNCH')"
        ),
        "PowerShell launcher ArgumentList must match INNO_SILENT_UPDATE_ARGS: {ps_script}"
    );

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");

    let iss = fs::read_to_string(repo_root.join("installer").join("flac_verifier.iss"))
        .expect("read installer/flac_verifier.iss");
    assert!(
        iss.contains("OutputBaseFilename=FLAC_Verifier_Setup_{#MyAppVersion}-win64"),
        "installer OutputBaseFilename contract changed"
    );
    assert!(
        iss.contains("Flags: nowait skipifnotsilent; Check: ShouldAutoRelaunch"),
        "silent [Run] entry must be gated by Check: ShouldAutoRelaunch"
    );
    assert!(
        !iss.lines()
            .any(|line| line.trim().ends_with("Flags: nowait skipifnotsilent")),
        "ungated skipifnotsilent [Run] entry must not exist"
    );
    assert!(
        iss.contains("function ShouldAutoRelaunch: Boolean;"),
        "ShouldAutoRelaunch helper missing from [Code]"
    );
    assert!(
        iss.contains("CompareText(ParamStr(I), '/AUTORELAUNCH') = 0"),
        "ShouldAutoRelaunch must check /AUTORELAUNCH"
    );
    assert!(
        iss.contains("ie4uinit.exe") && iss.contains("'-show'"),
        "CurStepChanged must preserve ie4uinit.exe -show icon cache refresh"
    );

    let workflow = fs::read_to_string(repo_root.join(".github").join("workflows").join("release.yml"))
        .expect("read .github/workflows/release.yml");
    assert!(workflow.contains("FLAC_Verifier_Setup_${ver}-win64.exe"));
    assert!(workflow.contains("FLAC_Verifier_${ver}-win64-portable.zip"));
    assert!(workflow.contains(r"installer\flac_verifier.iss"));

    assert_eq!(
        windows_installer_filename(APP_VERSION),
        format!("FLAC_Verifier_Setup_{APP_VERSION}-win64.exe")
    );
    assert_eq!(
        windows_portable_filename(APP_VERSION),
        format!("FLAC_Verifier_{APP_VERSION}-win64-portable.zip")
    );
}
