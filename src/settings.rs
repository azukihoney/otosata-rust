//! 利用者ごとの設定(`data\settings.json`)。読めない・壊れているときは既定値で動く。
//! Python 版 `app/otosata/settings.py` の移植。

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// 自動で捨てない守りを、最後に鳴ってから外すまでの分(SPEC §5)。
pub const RELEASE_MIN_DEFAULT: i64 = 30;

/// `#rrggbb` の形の文字列だけを通す。それ以外(文字列でない・桁が違う・16進でない)は None。
pub fn valid_color(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    let bytes = text.as_bytes();
    let ok = bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit);
    ok.then(|| text.to_owned())
}

/// 1〜1440 分の整数だけを通す。それ以外(真偽値・小数・文字列・範囲外)は既定の 30 分。
pub fn valid_minutes(value: &Value) -> i64 {
    match value.as_i64() {
        Some(minutes) if (1..=24 * 60).contains(&minutes) => minutes,
        _ => RELEASE_MIN_DEFAULT,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub path: PathBuf,
    /// None なら明暗のテーマの既定色。
    pub bar_color: Option<String>,
    /// 一度でも再生されたタブを、ブラウザに自動で捨てさせない。
    pub keep_played: bool,
    pub release_minutes: i64,
    /// 「鳴っていない」を開いておくか(最後の状態を覚える)。
    pub group_open: bool,
}

impl Settings {
    /// 既定値で作ってから、ファイルがあれば読む。
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let mut settings = Settings {
            path: path.into(),
            bar_color: None,
            keep_played: true,
            release_minutes: RELEASE_MIN_DEFAULT,
            group_open: false,
        };
        settings.reload();
        settings
    }

    /// 読めない・JSON でない・オブジェクトでないときは、何も変えずに戻る。
    pub fn reload(&mut self) {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return;
        };
        let Ok(Value::Object(data)) = serde_json::from_str::<Value>(&text) else {
            return;
        };
        let get = |key: &str| data.get(key).unwrap_or(&Value::Null);
        self.bar_color = valid_color(get("bar_color"));
        self.keep_played = get("keep_played").as_bool().unwrap_or(true);
        self.release_minutes = valid_minutes(get("release_minutes"));
        self.group_open = get("group_open").as_bool().unwrap_or(false);
    }

    /// 一時ファイルに書いてから置き換える(途中で落ちても壊れた設定を残さない)。
    pub fn save(&self) -> bool {
        self.try_save().is_ok()
    }

    fn try_save(&self) -> io::Result<()> {
        let data = json!({
            "bar_color": self.bar_color,
            "keep_played": self.keep_played,
            "release_minutes": self.release_minutes,
            "group_open": self.group_open,
        });
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = tmp_path(&self.path);
        fs::write(&tmp, serde_json::to_string_pretty(&data)?)?;
        fs::rename(&tmp, &self.path)
    }
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(".tmp");
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// `_dir` は使わないが、持っている間だけ一時フォルダが残る。`_` にすると即座に消える。
    fn setup() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("settings.json");
        (dir, path)
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn missing_file_is_default() {
        let (_dir, path) = setup();
        assert_eq!(Settings::load(&path).bar_color, None);
    }

    #[test]
    fn roundtrip() {
        let (_dir, path) = setup();
        let mut s = Settings::load(&path);
        s.bar_color = Some("#ff8800".into());
        assert!(s.save());
        assert_eq!(Settings::load(&path).bar_color.as_deref(), Some("#ff8800"));
        assert!(!tmp_path(&path).exists());
    }

    #[test]
    fn keep_played_roundtrip_and_defaults() {
        let (_dir, path) = setup();
        let mut s = Settings::load(&path);
        assert_eq!((s.keep_played, s.release_minutes), (true, 30)); // 既定: 守る・30分
        s.keep_played = false;
        s.release_minutes = 45;
        s.bar_color = Some("#ff8800".into());
        assert!(s.save());
        let r = Settings::load(&path);
        assert_eq!(
            (r.keep_played, r.release_minutes, r.bar_color.as_deref()),
            (false, 45, Some("#ff8800"))
        );
    }

    #[test]
    fn group_open_roundtrip() {
        let (_dir, path) = setup();
        let mut s = Settings::load(&path);
        assert!(!s.group_open); // 既定は畳む
        s.group_open = true;
        assert!(s.save());
        assert!(Settings::load(&path).group_open);
        write(&path, r#"{"group_open": "yes"}"#);
        assert!(!Settings::load(&path).group_open);
    }

    #[test]
    fn keep_played_bad_values() {
        let cases = [
            r#"{"keep_played": "no", "release_minutes": 0}"#,
            r#"{"keep_played": 0, "release_minutes": true}"#,
            r#"{"release_minutes": 1441}"#,
            r#"{"release_minutes": "30"}"#,
            r#"{"release_minutes": 1.5}"#,
        ];
        let (_dir, path) = setup();
        for bad in cases {
            write(&path, bad);
            let s = Settings::load(&path);
            assert_eq!((s.keep_played, s.release_minutes), (true, 30), "{bad}");
        }
    }

    #[test]
    fn old_settings_file_keeps_color() {
        let (_dir, path) = setup();
        write(&path, r##"{"bar_color": "#dcff7d"}"##); // 1c までの形
        let s = Settings::load(&path);
        assert_eq!(
            (s.bar_color.as_deref(), s.keep_played, s.release_minutes),
            (Some("#dcff7d"), true, 30)
        );
    }

    #[test]
    fn broken_json_is_default() {
        let (_dir, path) = setup();
        write(&path, "{not json");
        assert_eq!(Settings::load(&path).bar_color, None);
    }

    #[test]
    fn invalid_color_is_ignored() {
        let (_dir, path) = setup();
        for bad in [
            r#""red""#,
            r##""#12345""##,
            r##""#1234567""##,
            "123",
            r##""#gg0000""##,
            "null",
        ] {
            write(&path, &format!(r#"{{"bar_color": {bad}}}"#));
            assert_eq!(Settings::load(&path).bar_color, None, "{bad}");
        }
    }

    #[test]
    fn not_a_dict() {
        let (_dir, path) = setup();
        write(&path, "[1, 2]");
        assert_eq!(Settings::load(&path).bar_color, None);
    }

    #[test]
    fn valid_color_cases() {
        assert_eq!(valid_color(&json!("#A1b2C3")).as_deref(), Some("#A1b2C3"));
        assert_eq!(valid_color(&Value::Null), None);
        // Python 版の正規表現 `^#[0-9a-fA-F]{6}$` は、末尾の改行1つを許してしまう(`$` の性質)。Rust 版は許さない。
        assert_eq!(valid_color(&json!("#a1b2c3\n")), None);
    }
}
