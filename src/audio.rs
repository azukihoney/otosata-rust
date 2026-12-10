//! アプリごとの音量の「値」の形と、音声セッションを「アプリの行」にまとめる判断。Python 版 `audio.py` の前半。
//!
//! まとめ方(SPEC §4「アプリの行と音声セッション」):
//! - 同じ exe のセッションは1行にまとめる。システム音は1行。
//! - 表示の音量は最大値。ミュートは全部ミュートのときだけ「ミュート中」。
//!
//! **行のまとめ方(`AppInfo::key`)と、書き込む先(`SessionValue::token`)は別のもの**(計画 1a-2)。
//! key は「同じアプリ」をまとめるための名前で、アプリが再起動しても同じになる。
//! token は1つのセッションを指す名前(出力先 ID+InstanceIdentifier+内部の通し番号)で、
//! 再起動した同じ exe の新しいセッションとは別の token になる。書き込みは必ず token で行う。

use std::collections::BTreeSet;

/// システム音の行の key。
pub const SYSTEM_KEY: &str = "system";
/// 全体の音量の行の key(段階2a)。アプリの key(パス・`name:`・`pid:`)とは重ならない。
pub const MASTER_KEY: &str = "master";

/// Core Audio から読んだ1つのセッション(行にまとめる前)。
#[derive(Debug, Clone, PartialEq)]
pub struct RawSession {
    /// システム音なら true(`IsSystemSoundsSession`。Python 版の pid 0 の判定の代わり。学習ノート01)。
    pub is_system: bool,
    pub pid: u32,
    /// exe のフルパス。取れなければ空。
    pub exe: String,
    /// `chrome.exe` など。取れなければ空。
    pub proc_name: String,
    /// exe の FileDescription。取れなければ空。
    pub description: String,
    pub active: bool,
    pub volume: f32,
    pub muted: bool,
    /// Store アプリの AppUserModelId(SMTC との結び付けに使う。段階1e)。普通のアプリは空。
    pub aumid: String,
}

/// 画面の1行(アプリ1つ)。
#[derive(Debug, Clone, PartialEq)]
pub struct AppInfo {
    pub key: String,
    pub name: String,
    pub exe: String,
    pub volume: f32,
    pub muted: bool,
    pub active: bool,
    pub session_count: usize,
    pub is_system: bool,
    /// SMTC の出所の名前と突き合わせる名前(小文字)。
    pub ids: BTreeSet<String>,
}

/// 行の key。Windows のパスは大文字小文字を区別しないので、小文字にそろえる(Python の `os.path.normcase`)。
pub fn group_key(s: &RawSession) -> String {
    if s.is_system {
        SYSTEM_KEY.to_owned()
    } else if !s.exe.is_empty() {
        s.exe.to_lowercase().replace('/', "\\")
    } else if !s.proc_name.is_empty() {
        format!("name:{}", s.proc_name.to_lowercase())
    } else {
        format!("pid:{}", s.pid)
    }
}

/// パスの最後の部分(`\` と `/` の両方で区切る)。
fn basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// 最後の拡張子を外す(`GamePro.exe` → `GamePro`)。先頭の `.` だけの名前はそのまま。
fn strip_ext(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

pub fn display_name(s: &RawSession) -> String {
    if s.is_system {
        return "システム音".to_owned();
    }
    if !s.description.is_empty() {
        return s.description.clone();
    }
    let base = if s.proc_name.is_empty() {
        basename(&s.exe)
    } else {
        s.proc_name.as_str()
    };
    let stem = strip_ext(base);
    if stem.is_empty() {
        format!("pid {}", s.pid)
    } else {
        stem.to_owned()
    }
}

fn session_ids(s: &RawSession) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if s.is_system {
        return out;
    }
    let base = if s.exe.is_empty() {
        s.proc_name.as_str()
    } else {
        basename(&s.exe)
    };
    if !base.is_empty() {
        out.insert(base.to_lowercase());
    }
    if !s.aumid.is_empty() {
        out.insert(s.aumid.to_lowercase());
    }
    out
}

/// セッションを行にまとめる。行の順番は、その key が最初に現れた順(Python の dict と同じ)。
pub fn group_sessions(raw: &[RawSession]) -> Vec<AppInfo> {
    let mut groups: Vec<(String, Vec<&RawSession>)> = Vec::new();
    for s in raw {
        let key = group_key(s);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(s),
            None => groups.push((key, vec![s])),
        }
    }
    groups
        .into_iter()
        .map(|(key, ss)| {
            let first = ss[0];
            AppInfo {
                name: display_name(first),
                exe: first.exe.clone(),
                volume: ss.iter().map(|s| s.volume).fold(0.0, f32::max),
                muted: ss.iter().all(|s| s.muted),
                active: ss.iter().any(|s| s.active),
                session_count: ss.len(),
                is_system: key == SYSTEM_KEY,
                ids: ss.iter().flat_map(|s| session_ids(s)).collect(),
                key,
            }
        })
        .collect()
}

/// 鳴っている(active)ものを上、システム音は一番下。同じ組の中は名前順(大文字小文字を区別しない)。
pub fn sort_apps(apps: &mut [AppInfo]) {
    apps.sort_by_key(|a| (a.is_system, !a.active, a.name.to_lowercase()));
}

/// 既定の出力機器の、全体の音量(段階2a)。
#[derive(Debug, Clone, PartialEq)]
pub struct Master {
    pub device_id: String,
    pub device_name: String,
    pub volume: f32,
    pub muted: bool,
}

/// 出力機器。
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// 1つのセッションの、書き込む先としての名前と今の値。COM の参照は含めない(ワーカーの中だけに置く)。
#[derive(Debug, Clone, PartialEq)]
pub struct SessionValue {
    /// 書き込む先。出力先 ID+InstanceIdentifier+内部の通し番号。
    pub token: String,
    /// どの行に入るか。
    pub key: String,
    pub muted: bool,
    /// 再起動をまたぐ系統(SessionIdentifier)。段階2のソロの引継ぎで使う。
    pub identifier: String,
}

/// ワーカーが1回の取得で読んだ全部。GUI へはこの写しが渡る。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AudioFrame {
    /// 既定の出力先の ID。空なら出力先が無い。
    pub endpoint: String,
    pub apps: Vec<AppInfo>,
    pub master: Option<Master>,
    pub sessions: Vec<SessionValue>,
    /// 列挙の途中でセッションが消えて、飛ばしたものがあれば false(全部が失敗にはしない)。
    pub complete: bool,
}

pub fn clamp01(v: f32) -> f32 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(pid: u32, exe: &str, name: &str, desc: &str) -> RawSession {
        RawSession {
            is_system: false,
            pid,
            exe: exe.to_owned(),
            proc_name: name.to_owned(),
            description: desc.to_owned(),
            active: true,
            volume: 1.0,
            muted: false,
            aumid: String::new(),
        }
    }

    fn system() -> RawSession {
        RawSession {
            is_system: true,
            ..raw(0, "", "", "")
        }
    }

    // test_audio.GroupTest.test_same_exe_is_one_row
    #[test]
    fn group_same_exe_is_one_row() {
        let apps = group_sessions(&[
            RawSession {
                volume: 0.3,
                ..raw(10, r"C:\A\chrome.exe", "chrome.exe", "Helium")
            },
            RawSession {
                volume: 0.7,
                ..raw(11, r"c:\a\CHROME.EXE", "chrome.exe", "Helium")
            },
        ]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Helium");
        assert_eq!(apps[0].session_count, 2);
        assert_eq!(apps[0].volume, 0.7); // 表示は最大値
    }

    // test_audio.GroupTest.test_mute_only_when_all_muted
    #[test]
    fn group_mute_only_when_all_muted() {
        let m = |muted| RawSession {
            muted,
            ..raw(1, "x.exe", "", "")
        };
        assert!(!group_sessions(&[m(true), m(false)])[0].muted);
        assert!(group_sessions(&[m(true), m(true)])[0].muted);
    }

    // test_audio.GroupTest.test_active_if_any
    #[test]
    fn group_active_if_any() {
        let a = |active| RawSession {
            active,
            ..raw(1, "x.exe", "", "")
        };
        assert!(group_sessions(&[a(false), a(true)])[0].active);
    }

    // test_audio.GroupTest.test_system_and_names
    #[test]
    fn group_system_and_names() {
        let apps = group_sessions(&[
            system(),
            raw(5, r"C:\G\GamePro.exe", "GamePro.exe", ""),
            raw(6, "", "svc.exe", ""),
            raw(7, "", "", ""),
        ]);
        let get = |k: &str| apps.iter().find(|a| a.key == k).unwrap();
        assert_eq!(get(SYSTEM_KEY).name, "システム音");
        assert!(get(SYSTEM_KEY).is_system);
        assert_eq!(get(r"c:\g\gamepro.exe").name, "GamePro"); // 説明が空なら exe 名
        assert_eq!(get("name:svc.exe").name, "svc");
        assert!(apps.iter().any(|a| a.key == "pid:7"));
    }

    // test_audio.GroupTest.test_sort
    #[test]
    fn group_sort() {
        let mut apps = group_sessions(&[
            system(),
            RawSession {
                active: false,
                ..raw(1, "b.exe", "b.exe", "Beta")
            },
            RawSession {
                active: false,
                ..raw(2, "a.exe", "a.exe", "alpha")
            },
            raw(3, "z.exe", "z.exe", "Zed"),
        ]);
        sort_apps(&mut apps);
        let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Zed", "alpha", "Beta", "システム音"]);
    }

    #[test]
    fn ids_are_exe_name_and_aumid_lowercase() {
        let apps = group_sessions(&[RawSession {
            aumid: "Spotify.App".to_owned(),
            ..raw(1, r"C:\X\MPV.exe", "mpv.exe", "")
        }]);
        let ids: Vec<_> = apps[0].ids.iter().map(String::as_str).collect();
        assert_eq!(ids, ["mpv.exe", "spotify.app"]);
        assert!(group_sessions(&[system()])[0].ids.is_empty());
    }

    #[test]
    fn clamp01_keeps_range() {
        assert_eq!(clamp01(1.7), 1.0);
        assert_eq!(clamp01(-0.2), 0.0);
        assert_eq!(clamp01(f32::NAN), 0.0);
        assert_eq!(clamp01(0.4), 0.4);
    }
}
