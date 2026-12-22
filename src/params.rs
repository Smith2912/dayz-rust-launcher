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
    pub non_launcher_parameters: Vec<String>, // what gets handed to DayZ_x64.exe
}

impl CommandParameters {
    pub fn parse(parameters: &[String]) -> Self {
        let has = |p: &str| parameters.iter().any(|a| a.eq_ignore_ascii_case(p));

        // ExtractNonLauncherCommandLine: keep args that don't end with '=' and aren't
        // launcher params, and don't start with a launcher param that ends with '='.
        let kept: Vec<String> = parameters
            .iter()
            .filter(|a| {
                !a.trim().is_empty()
                    && !(a.ends_with('=')
                        || LAUNCHER_PARAMS.iter().any(|lp| a.eq_ignore_ascii_case(lp)))
                    && !LAUNCHER_PARAMS.iter().any(|lp| {
                        lp.ends_with('=')
                            && a.to_ascii_lowercase().starts_with(&lp.to_ascii_lowercase())
                    })
            })
            .map(|a| {
                if a.starts_with('+') {
                    a.clone()
                } else {
                    urlencoding::decode(a)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| a.clone())
                }
            })
            .collect();

        Self {
            disable_hw_acceleration: has("-nohwa"),
            safe_mode: has("-safemode"),
            no_launcher: has("-nolauncher"),
            dev_mode: has("-devmode"),
            use_battl_eye: has("-useBE"),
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
}
