use crate::node::FileTime;
use chrono::{Local, TimeZone};
use config_file::FromConfigFile;
use regex::Regex;
use serde::Deserialize;
use std::path::Path;
use std::path::PathBuf;
use std::process;

use crate::cli::Cli;
use crate::dir_walker::Operator;
use crate::display::get_number_format;

pub static DAY_SECONDS: i64 = 24 * 60 * 60;

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub struct Config {
    pub display_full_paths: Option<bool>,
    pub display_apparent_size: Option<bool>,
    pub reverse: Option<bool>,
    pub no_colors: Option<bool>,
    pub force_colors: Option<bool>,
    pub dim: Option<bool>,
    pub no_bars: Option<bool>,
    pub skip_total: Option<bool>,
    pub screen_reader: Option<bool>,
    pub ignore_hidden: Option<bool>,
    pub limit_filesystem: Option<bool>,
    pub shared_blocks: Option<bool>,
    pub output_format: Option<String>,
    pub min_size: Option<String>,
    pub only_dir: Option<bool>,
    pub only_file: Option<bool>,
    pub disable_progress: Option<bool>,
    pub depth: Option<usize>,
    pub bars_on_right: Option<bool>,
    pub threads: Option<usize>,
    pub output_json: Option<bool>,
    pub print_errors: Option<bool>,
    pub files0_from: Option<String>,
    pub number_of_lines: Option<usize>,
    pub files_from: Option<String>,
    pub collapse: Option<Vec<String>>,
    pub ignore_directory: Option<Vec<String>>,
    pub invert_filter: Option<Vec<String>>,
}

impl Config {
    pub fn validate_conflicts(&self, options: &Cli) -> Result<(), &'static str> {
        let only_dir = self.get_only_dir(options);
        let only_file = self.get_only_file(options);

        if only_dir && only_file {
            return Err("--only-dir cannot be used with --only-file");
        }

        if options.filter.is_some()
            && (self.invert_filter.is_some() || options.invert_filter.is_some())
        {
            return Err("--filter cannot be used with --invert-filter");
        }

        if options.file_types {
            if self.depth.is_some() || options.depth.is_some() {
                return Err("--file-types cannot be used with --depth");
            }
            if only_dir {
                return Err("--file-types cannot be used with --only-dir");
            }
            if self.invert_filter.is_some() || options.invert_filter.is_some() {
                return Err("--file-types cannot be used with --invert-filter");
            }
        }

        Ok(())
    }

    pub fn get_path_list<'a>(&'a self, options: &'a Cli) -> Option<(&'a str, bool)> {
        options
            .files0_from
            .as_deref()
            .map(|path| (path, true))
            .or_else(|| options.files_from.as_deref().map(|path| (path, false)))
            .or_else(|| self.files0_from.as_deref().map(|path| (path, true)))
            .or_else(|| self.files_from.as_deref().map(|path| (path, false)))
    }

    pub fn get_no_colors(&self, options: &Cli) -> bool {
        Some(true) == self.no_colors || options.no_colors
    }
    pub fn get_force_colors(&self, options: &Cli) -> bool {
        Some(true) == self.force_colors || options.force_colors
    }
    pub fn get_disable_progress(&self, options: &Cli) -> bool {
        Some(true) == self.disable_progress || options.no_progress
    }
    pub fn get_apparent_size(&self, options: &Cli) -> bool {
        Some(true) == self.display_apparent_size || options.apparent_size
    }
    pub fn get_ignore_hidden(&self, options: &Cli) -> bool {
        Some(true) == self.ignore_hidden || options.ignore_hidden
    }
    pub fn get_limit_filesystem(&self, options: &Cli) -> bool {
        Some(true) == self.limit_filesystem || options.limit_filesystem
    }
    pub fn get_shared_blocks(&self, options: &Cli) -> bool {
        Some(true) == self.shared_blocks || options.shared_blocks
    }
    pub fn get_full_paths(&self, options: &Cli) -> bool {
        Some(true) == self.display_full_paths || options.full_paths
    }
    pub fn get_reverse(&self, options: &Cli) -> bool {
        Some(true) == self.reverse || options.reverse
    }
    pub fn get_no_bars(&self, options: &Cli) -> bool {
        Some(true) == self.no_bars || options.no_percent_bars
    }
    pub fn get_output_format(&self, options: &Cli) -> String {
        let out_fmt = options.output_format;
        (match out_fmt {
            None => match &self.output_format {
                None => "".to_string(),
                Some(x) => x.to_string(),
            },
            Some(x) => x.to_string(),
        })
        .to_lowercase()
    }

    pub fn get_filetime(&self, options: &Cli) -> Option<FileTime> {
        options.filetime.map(FileTime::from)
    }

    pub fn get_skip_total(&self, options: &Cli) -> bool {
        Some(true) == self.skip_total || options.skip_total
    }
    pub fn get_screen_reader(&self, options: &Cli) -> bool {
        Some(true) == self.screen_reader || options.screen_reader
    }
    pub fn get_depth(&self, options: &Cli) -> usize {
        if let Some(v) = options.depth {
            return v;
        }

        self.depth.unwrap_or(usize::MAX)
    }
    pub fn get_min_size(&self, options: &Cli) -> Option<usize> {
        let size_from_param = options.min_size.as_ref();
        self._get_min_size(size_from_param)
    }
    fn _get_min_size(&self, min_size: Option<&String>) -> Option<usize> {
        let size_from_param = min_size.and_then(|a| convert_min_size(a));

        if size_from_param.is_none() {
            self.min_size
                .as_ref()
                .and_then(|a| convert_min_size(a.as_ref()))
        } else {
            size_from_param
        }
    }
    pub fn get_only_dir(&self, options: &Cli) -> bool {
        Some(true) == self.only_dir || options.only_dir
    }

    pub fn get_print_errors(&self, options: &Cli) -> bool {
        Some(true) == self.print_errors || options.print_errors
    }
    pub fn get_only_file(&self, options: &Cli) -> bool {
        Some(true) == self.only_file || options.only_file
    }
    pub fn get_bars_on_right(&self, options: &Cli) -> bool {
        Some(true) == self.bars_on_right || options.bars_on_right
    }
    pub fn get_dim(&self, options: &Cli) -> bool {
        Some(true) == self.dim || options.dim
    }
    pub fn get_threads(&self, options: &Cli) -> Option<usize> {
        let from_cmd_line = options.threads;
        if from_cmd_line.is_none() {
            self.threads
        } else {
            from_cmd_line
        }
    }
    pub fn get_output_json(&self, options: &Cli) -> bool {
        Some(true) == self.output_json || options.output_json
    }

    pub fn get_number_of_lines(&self, options: &Cli) -> Option<usize> {
        let from_cmd_line = options.number_of_lines;
        if from_cmd_line.is_none() {
            self.number_of_lines
        } else {
            from_cmd_line
        }
    }

    pub fn get_modified_time_operator(&self, options: &Cli) -> Option<(Operator, i64)> {
        get_filter_time_operator(options.mtime.as_ref(), get_current_date_epoch_seconds())
    }

    pub fn get_accessed_time_operator(&self, options: &Cli) -> Option<(Operator, i64)> {
        get_filter_time_operator(options.atime.as_ref(), get_current_date_epoch_seconds())
    }

    pub fn get_changed_time_operator(&self, options: &Cli) -> Option<(Operator, i64)> {
        get_filter_time_operator(options.ctime.as_ref(), get_current_date_epoch_seconds())
    }

    pub fn get_collapse(&self, options: &Cli) -> Option<Vec<String>> {
        // command line wins, as in get_threads and get_number_of_lines
        if options.collapse.is_none() {
            self.collapse.clone()
        } else {
            options.collapse.clone()
        }
    }

    pub fn get_ignore_directory(&self, options: &Cli) -> Option<Vec<String>> {
        if options.ignore_directory.is_none() {
            self.ignore_directory.clone()
        } else {
            options.ignore_directory.clone()
        }
    }

    pub fn get_invert_filter(&self, options: &Cli) -> Option<Vec<String>> {
        if options.invert_filter.is_none() {
            self.invert_filter.clone()
        } else {
            options.invert_filter.clone()
        }
    }
}

fn get_current_date_epoch_seconds() -> i64 {
    // calculate current date epoch seconds
    let now = Local::now();
    let current_date = now.date_naive();

    let current_date_time = current_date.and_hms_opt(0, 0, 0).unwrap();
    Local
        .from_local_datetime(&current_date_time)
        .earliest()
        .unwrap()
        .timestamp()
}

fn get_filter_time_operator(
    option_value: Option<&String>,
    current_date_epoch_seconds: i64,
) -> Option<(Operator, i64)> {
    match option_value {
        Some(val) => {
            let days = val.parse::<i64>().unwrap_or_else(|_| {
                eprintln!("Invalid value for time filter: {val:?}");
                process::exit(1)
            });
            let time = current_date_epoch_seconds - days.abs() * DAY_SECONDS;
            // the parse above rejects an empty string, so there is a first char
            match val.chars().next().unwrap_or_else(|| {
                eprintln!("Invalid value for time filter: {val:?}");
                process::exit(1)
            }) {
                '+' => Some((Operator::LessThan, time - DAY_SECONDS)),
                '-' => Some((Operator::GreaterThan, time)),
                _ => Some((Operator::Equal, time - DAY_SECONDS)),
            }
        }
        None => None,
    }
}

fn convert_min_size(input: &str) -> Option<usize> {
    let re = Regex::new(r"^([0-9]+)(\w*)$").unwrap();

    if let Some(cap) = re.captures(input) {
        let (_, [digits, letters]) = cap.extract();

        let parsed = digits.parse::<usize>().ok().and_then(|parsed_digits| {
            if letters.is_empty() {
                Some(parsed_digits)
            } else {
                match get_number_format(&letters.to_lowercase()) {
                    Some((multiple, _)) => usize::try_from(multiple)
                        .ok()
                        .and_then(|multiple| parsed_digits.checked_mul(multiple)),
                    None => None,
                }
            }
        });

        match parsed {
            Some(min_size) => Some(min_size),
            None => {
                eprintln!("Ignoring invalid min-size: {input}");
                None
            }
        }
    } else {
        eprintln!("Ignoring invalid min-size: {input}");
        None
    }
}

fn get_config_locations(base: PathBuf, config_home: Option<PathBuf>) -> Vec<PathBuf> {
    let config_home = config_home.unwrap_or_else(|| base.join(".config"));
    vec![
        base.join(".dust.toml"),
        config_home.join("dust").join("config.toml"),
    ]
}

pub fn get_config(conf_path: Option<&String>) -> Config {
    match conf_path {
        Some(path_str) => {
            let path = Path::new(path_str);
            if path.exists() {
                match Config::from_config_file(path) {
                    Ok(config) => return config,
                    Err(e) => {
                        eprintln!("Ignoring invalid config file '{}': {}", path.display(), e)
                    }
                }
            } else {
                eprintln!("Config file {:?} doesn't exists", path.display());
            }
        }
        None => {
            if let Some(home) = std::env::home_dir() {
                let config_home = std::env::var_os("XDG_CONFIG_HOME")
                    .filter(|path| !path.is_empty() && Path::new(path).is_absolute())
                    .map(PathBuf::from);

                for path in get_config_locations(home, config_home) {
                    if path.exists()
                        && let Ok(config) = Config::from_config_file(&path)
                    {
                        return config;
                    }
                }
            }
        }
    }
    Config {
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;
    use chrono::{Datelike, Timelike};
    use clap::Parser;

    #[test]
    fn config_locations_use_xdg_config_home() {
        let home = PathBuf::from("/home/test");
        let config_home = PathBuf::from("/tmp/config");

        assert_eq!(
            get_config_locations(home.clone(), Some(config_home)),
            vec![
                home.join(".dust.toml"),
                PathBuf::from("/tmp/config/dust/config.toml"),
            ]
        );
        assert_eq!(
            get_config_locations(home.clone(), None),
            vec![
                home.join(".dust.toml"),
                home.join(".config/dust/config.toml"),
            ]
        );
    }

    #[test]
    fn test_get_current_date_epoch_seconds() {
        let epoch_seconds = get_current_date_epoch_seconds();
        let dt = Local.timestamp_opt(epoch_seconds, 0).unwrap();

        assert_eq!(dt.hour(), 0);
        assert_eq!(dt.minute(), 0);
        assert_eq!(dt.second(), 0);
        assert_eq!(dt.date_naive().day(), Local::now().date_naive().day());
        assert_eq!(dt.date_naive().month(), Local::now().date_naive().month());
        assert_eq!(dt.date_naive().year(), Local::now().date_naive().year());
    }

    #[test]
    fn test_conversion() {
        assert_eq!(convert_min_size("55"), Some(55));
        assert_eq!(convert_min_size("12344321"), Some(12344321));
        assert_eq!(convert_min_size("95RUBBISH"), None);
        assert_eq!(convert_min_size("10Ki"), Some(10 * 1024));
        assert_eq!(convert_min_size("10MiB"), Some(10 * 1024usize.pow(2)));
        assert_eq!(convert_min_size("10M"), Some(10 * 1024usize.pow(2)));
        assert_eq!(convert_min_size("10Mb"), Some(10 * 1000usize.pow(2)));
        assert_eq!(convert_min_size("2Gi"), Some(2 * 1024usize.pow(3)));
        assert_eq!(convert_min_size("1.5M"), None);
        assert_eq!(convert_min_size("1 M"), None);
        assert_eq!(convert_min_size("-5"), None);

        // Values too large to represent must not panic or silently wrap:
        // they are rejected like any other invalid value.
        // ("99999999T" overflows the u64 multiplication on 64-bit targets, and
        // its multiplier does not fit a 32-bit usize; "18446744073709551616"
        // is 2^64, which fits no usize.)
        assert_eq!(convert_min_size("99999999T"), None);
        assert_eq!(convert_min_size("18446744073709551616"), None);
        // The largest representable value is accepted on any target.
        assert_eq!(convert_min_size(&usize::MAX.to_string()), Some(usize::MAX));
    }

    #[test]
    fn test_min_size_from_config_applied_or_overridden() {
        let c = Config {
            min_size: Some("1KiB".to_owned()),
            ..Default::default()
        };
        assert_eq!(c._get_min_size(None), Some(1024));
        assert_eq!(c._get_min_size(Some(&"2KiB".into())), Some(2048));

        assert_eq!(c._get_min_size(Some(&"1kb".into())), Some(1000));
        assert_eq!(c._get_min_size(Some(&"2KB".into())), Some(2000));
    }

    #[test]
    fn test_get_depth() {
        // No config and no flag.
        let c = Config::default();
        let args = get_args(vec![]);
        assert_eq!(c.get_depth(&args), usize::MAX);

        // Config is not defined and flag is defined.
        let c = Config::default();
        let args = get_args(vec!["dust", "--depth", "5"]);
        assert_eq!(c.get_depth(&args), 5);

        // Config is defined and flag is not defined.
        let c = Config {
            depth: Some(3),
            ..Default::default()
        };
        let args = get_args(vec![]);
        assert_eq!(c.get_depth(&args), 3);

        // Both config and flag are defined.
        let c = Config {
            depth: Some(3),
            ..Default::default()
        };
        let args = get_args(vec!["dust", "--depth", "5"]);
        assert_eq!(c.get_depth(&args), 5);
    }

    fn get_args(args: Vec<&str>) -> Cli {
        Cli::parse_from(args)
    }

    #[test]
    fn test_get_filetime() {
        // No config and no flag.
        let c = Config::default();
        let args = get_filetime_args(vec!["dust"]);
        assert_eq!(c.get_filetime(&args), None);

        // Config is not defined and flag is defined as access time
        let c = Config::default();
        let args = get_filetime_args(vec!["dust", "--filetime", "a"]);
        assert_eq!(c.get_filetime(&args), Some(FileTime::Accessed));

        let c = Config::default();
        let args = get_filetime_args(vec!["dust", "--filetime", "accessed"]);
        assert_eq!(c.get_filetime(&args), Some(FileTime::Accessed));

        // Config is not defined and flag is defined as modified time
        let c = Config::default();
        let args = get_filetime_args(vec!["dust", "--filetime", "m"]);
        assert_eq!(c.get_filetime(&args), Some(FileTime::Modified));

        let c = Config::default();
        let args = get_filetime_args(vec!["dust", "--filetime", "modified"]);
        assert_eq!(c.get_filetime(&args), Some(FileTime::Modified));

        // Config is not defined and flag is defined as changed time
        let c = Config::default();
        let args = get_filetime_args(vec!["dust", "--filetime", "c"]);
        assert_eq!(c.get_filetime(&args), Some(FileTime::Changed));

        let c = Config::default();
        let args = get_filetime_args(vec!["dust", "--filetime", "changed"]);
        assert_eq!(c.get_filetime(&args), Some(FileTime::Changed));
    }

    fn get_filetime_args(args: Vec<&str>) -> Cli {
        Cli::parse_from(args)
    }

    #[test]
    fn test_get_number_of_lines() {
        // No config and no flag.
        let c = Config::default();
        let args = get_args(vec![]);
        assert_eq!(c.get_number_of_lines(&args), None);

        // Config is not defined and flag is defined.
        let c = Config::default();
        let args = get_args(vec!["dust", "--number-of-lines", "5"]);
        assert_eq!(c.get_number_of_lines(&args), Some(5));

        // Config is defined and flag is not defined.
        let c = Config {
            number_of_lines: Some(3),
            ..Default::default()
        };
        let args = get_args(vec![]);
        assert_eq!(c.get_number_of_lines(&args), Some(3));

        // Both config and flag are defined.
        let c = Config {
            number_of_lines: Some(3),
            ..Default::default()
        };
        let args = get_args(vec!["dust", "--number-of-lines", "5"]);
        assert_eq!(c.get_number_of_lines(&args), Some(5));
    }

    #[test]
    fn test_get_number_of_lines_with_output_json() {
        // Json output and no number-of-lines: main defaults this to usize::MAX.
        let c = Config::default();
        let args = get_args(vec!["dust", "--output-json"]);
        assert!(c.get_output_json(&args));
        assert_eq!(c.get_number_of_lines(&args), None);

        // Json output from config and no number-of-lines.
        let c = Config {
            output_json: Some(true),
            ..Default::default()
        };
        let args = get_args(vec![]);
        assert!(c.get_output_json(&args));
        assert_eq!(c.get_number_of_lines(&args), None);

        // An explicit number-of-lines still wins over the json default.
        let c = Config::default();
        let args = get_args(vec!["dust", "--output-json", "--number-of-lines", "5"]);
        assert!(c.get_output_json(&args));
        assert_eq!(c.get_number_of_lines(&args), Some(5));

        // A number-of-lines from the config file also wins.
        let c = Config {
            number_of_lines: Some(3),
            ..Default::default()
        };
        let args = get_args(vec!["dust", "--output-json"]);
        assert!(c.get_output_json(&args));
        assert_eq!(c.get_number_of_lines(&args), Some(3));
    }
}
