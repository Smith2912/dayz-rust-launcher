//! Port of LauncherCommandParametersProcessor + CmdLineParametersHelper.
//! Launcher-owned parameters are stripped; everything else becomes the game command line.

const LAUNCHER_PARAMS: &[&str] = &[
    "-nolauncher",
    "-nohwa",
    "-safemode",
    "restart",
    "restartAsPriviledged",
    "-devmode",
    "-useBE",
    "-inGame=",
    "-openedFrom=",
    "-skipserverbrowser",
];

#[derive(Debug, Default, Clone)]
pub struct CommandParameters {
    pub disable_hw_acceleration: bool,        // -nohwa
    pub safe_mode: bool,                      // -safemode
    pub no_launcher: bool,                    // -nolauncher
    pub dev_mode: bool,                       // -devmode
    pub use_battl_eye: bool,                  // -useBE
    pub connect_uri: Option<crate::protocol::ConnectUri>, // dayz://connect/...
    pub invalid_connect_uri: bool,
    pub non_launcher_parameters: Vec<String>, // what gets handed to DayZ_x64.exe
}

impl CommandParameters {
    pub fn parse(parameters: &[String]) -> Self {
        let has = |p: &str| parameters.iter().any(|a| a.eq_ignore_ascii_case(p));
        let mut connect_uri = None;
        let mut invalid_connect_uri = false;

        // ExtractNonLauncherCommandLine: keep args that don't end with '=' and aren't
        // launcher params, and don't start with a launcher param that ends with '='.
        // Intercept any dayz:// URI before it can reach DayZ_x64.exe.
        let mut kept = Vec::new();
        for a in parameters {
            if a.trim().is_empty() {
                continue;
            }
            if crate::protocol::is_dayz_uri(a) {
                if connect_uri.is_none() && !invalid_connect_uri {
                    match crate::protocol::parse_connect_uri(a) {
                        Some(uri) => connect_uri = Some(uri),
                        None => invalid_connect_uri = true,
                    }
                }
                continue;
            }
            if a.ends_with('=')
                || LAUNCHER_PARAMS.iter().any(|lp| a.eq_ignore_ascii_case(lp))
                || LAUNCHER_PARAMS.iter().any(|lp| {
                    lp.ends_with('=')
                        && a.to_ascii_lowercase().starts_with(&lp.to_ascii_lowercase())
                })
            {
                continue;
            }
            let decoded = if a.starts_with('+') {
                a.clone()
            } else {
                urlencoding::decode(a)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| a.clone())
            };
            kept.push(decoded);
        }

        Self {
            disable_hw_acceleration: has("-nohwa"),
            safe_mode: has("-safemode"),
            no_launcher: has("-nolauncher"),
            dev_mode: has("-devmode"),
            use_battl_eye: has("-useBE"),
            connect_uri,
            invalid_connect_uri,
            non_launcher_parameters: kept,
        }
    }
}

/// CmdLineParametersHelper.ParametersContainsServerParameter
pub fn parameters_contains_server(parameters: &[String]) -> bool {
    parameters.iter().any(|a| a.eq_ignore_ascii_case("-server"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_launcher_params_keeps_game_params() {
        let args: Vec<String> = [
            "-nolauncher",
            "-useBE",
            "-mod=!dzbl\\@CannabisPlus_1932611410",
            "-skipserverbrowser",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let p = CommandParameters::parse(&args);
        assert!(p.no_launcher);
        assert!(p.use_battl_eye);
        assert_eq!(
            p.non_launcher_parameters,
            ["-mod=!dzbl\\@CannabisPlus_1932611410"]
        );
    }

    #[test]
    fn server_param_detection() {
        assert!(parameters_contains_server(&split("-server -port=2302")));
        assert!(!parameters_contains_server(&split("-mod=foo")));
    }

    #[test]
    fn intercepts_dayz_uri_and_never_forwards_to_game() {
        let args: Vec<String> = [
            "dayz://connect/192.0.2.50:2302/27016",
            "-name=Scout",
            "dayz://connect/evil?password=123",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let p = CommandParameters::parse(&args);
        assert_eq!(
            p.connect_uri,
            Some(crate::protocol::ConnectUri {
                ip: "192.0.2.50".into(),
                port: 2302,
                query_port: Some(27016),
            })
        );
        assert!(!p.invalid_connect_uri);
        assert_eq!(p.non_launcher_parameters, ["-name=Scout"]);

        let bad = CommandParameters::parse(&["dayz://connect/0.0.0.0:2302".into()]);
        assert!(bad.connect_uri.is_none());
        assert!(bad.invalid_connect_uri);
        assert!(bad.non_launcher_parameters.is_empty());
    }
}

/// Use Windows' command line grammar only for the free-form editor. Every
/// structured value is passed directly to Command::args as a single argument.
pub fn split(line: &str) -> Vec<String> {
    #[link(name = "shell32")]
    extern "system" {
        fn CommandLineToArgvW(line: *const u16, count: *mut i32) -> *mut *mut u16;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(ptr: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    }
    let input: Vec<u16> = format!("DayZ.exe {line}")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut count = 0;
    // The API returns a contiguous allocation of count pointers and their NUL-terminated strings.
    unsafe {
        let ptr = CommandLineToArgvW(input.as_ptr(), &mut count);
        if ptr.is_null() {
            return vec![];
        }
        let args = std::slice::from_raw_parts(ptr, count as usize)
            .iter()
            .skip(1)
            .map(|&p| {
                let mut len = 0;
                while *p.add(len) != 0 {
                    len += 1
                }
                String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
            })
            .collect();
        LocalFree(ptr.cast());
        args
    }
}
pub fn join(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
                return arg.clone();
            }
            let mut out = String::from("\"");
            let mut slashes = 0;
            for ch in arg.chars() {
                if ch == '\\' {
                    slashes += 1;
                    continue;
                }
                out.push_str(&"\\".repeat(if ch == '"' { slashes * 2 + 1 } else { slashes }));
                slashes = 0;
                out.push(ch);
            }
            out.push_str(&"\\".repeat(slashes * 2));
            out.push('"');
            out
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn key(arg: &str) -> &str {
    arg.split_once('=').map_or(arg, |p| p.0)
}
pub fn apply_fast_join_flags(args: &mut Vec<String>, cpu_count: usize) {
    let defaults = [
        "-noSplash".to_owned(),
        "-skipIntro".to_owned(),
        "-noPause".to_owned(),
        "-world=empty".to_owned(),
        format!("-cpuCount={}", cpu_count.clamp(2, 16)),
    ];
    for flag in defaults {
        let flag_key = key(&flag);
        if !args.iter().any(|a| key(a).eq_ignore_ascii_case(flag_key)) {
            args.push(flag);
        }
    }
}

pub fn compose(
    raw: &str,
    fields: Vec<String>,
    mods: Option<Vec<String>>,
    server: Option<(&str, u16)>,
) -> Vec<String> {
    let mut args = split(raw);
    for field in fields {
        args.retain(|a| !key(a).eq_ignore_ascii_case(key(&field)));
        args.push(field);
    }
    if mods.as_ref().is_none_or(|m| !m.is_empty()) {
        args.retain(|a| {
            !key(a).eq_ignore_ascii_case("-mod")
                && !(mods.is_none() && key(a).eq_ignore_ascii_case("-par"))
        });
        if let Some(paths) = mods {
            args.insert(0, format!("-mod={}", paths.join(";")))
        }
    }
    if let Some((host, port)) = server {
        args.retain(|a| {
            !["-connect", "-port"]
                .iter()
                .any(|k| key(a).eq_ignore_ascii_case(k))
        });
        args.push(format!("-connect={host}:{port}"));
    }
    args
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    #[test]
    fn quote_round_trip() {
        let args = [
            r"-mod=C:\My Mods\@Base;!Workshop\@Another",
            r"-profiles=C:\DayZ Data\",
            r#"-name=John "Doe""#,
            "",
            "-name=阿明",
        ]
        .map(String::from);
        assert_eq!(split(&join(&args)), args);
    }
    #[test]
    fn overrides_and_join_are_single_arguments() {
        let raw = r#""-mod=@old mod" -NAME=old -connect=old -port=101 "-password=two words""#;
        assert_eq!(
            compose(
                raw,
                vec!["-name=Two Words".into()],
                Some(vec!["@New Mod".into(), "@Other".into()]),
                Some(("127.0.0.1", 2302))
            ),
            [
                "-mod=@New Mod;@Other",
                "-password=two words",
                "-name=Two Words",
                "-connect=127.0.0.1:2302"
            ]
        );
        assert_eq!(
            compose(raw, vec![], None, None),
            [
                "-NAME=old",
                "-connect=old",
                "-port=101",
                "-password=two words"
            ]
        );
        assert!(!parameters_contains_server(&split(
            r#""-name=not -server""#
        )));
    }

    #[test]
    fn fast_join_flags_append_without_duplicating_user_overrides() {
        let mut empty = Vec::new();
        apply_fast_join_flags(&mut empty, 12);
        assert_eq!(
            empty,
            [
                "-noSplash",
                "-skipIntro",
                "-noPause",
                "-world=empty",
                "-cpuCount=12"
            ]
        );

        let mut custom = vec![
            "-NOSPLASH".into(),
            "-world=enoch".into(),
            "-cpucount=6".into(),
            "-noPause=1".into(),
            "-connect=192.0.2.1:2302".into(),
        ];
        apply_fast_join_flags(&mut custom, 16);
        assert_eq!(
            custom,
            [
                "-NOSPLASH",
                "-world=enoch",
                "-cpucount=6",
                "-noPause=1",
                "-connect=192.0.2.1:2302",
                "-skipIntro",
            ]
        );
    }
}
