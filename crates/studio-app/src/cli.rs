//! 실행 인자. 이름과 뜻은 OBS Studio 와 같다.
//!
//! 바로 가기나 작업 스케줄러에서 "켜자마자 방송 시작" 같은 일을 시킬 때 쓴다.

use std::sync::OnceLock;

use serde::Serialize;

/// 실행 인자에서 읽은 것. 적지 않은 것은 꺼짐(없음)이다.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Launch {
    /// `--startstreaming`: 켜자마자 송출을 시작한다.
    pub start_streaming: bool,
    /// `--startrecording`: 켜자마자 녹화를 시작한다.
    pub start_recording: bool,
    /// `--startvirtualcam`: 켜자마자 가상 카메라를 켠다.
    pub start_virtualcam: bool,
    /// `--startreplaybuffer`: 켜자마자 다시보기 버퍼를 켠다.
    pub start_replaybuffer: bool,
    /// `--scene <이름>`: 이 장면으로 시작한다.
    pub scene: Option<String>,
    /// `--collection <이름>`: 이 장면 묶음으로 시작한다.
    pub collection: Option<String>,
    /// `--profile <이름>`: 이 프로필로 시작한다.
    pub profile: Option<String>,
    /// `--studio-mode`: 스튜디오 모드를 켠 채 시작한다.
    pub studio_mode: bool,
    /// `--minimize-to-tray`: 창을 알림 영역으로 숨긴 채 시작한다.
    pub minimize_to_tray: bool,
    /// `--disable-updater`: 새 버전을 저절로 확인하지 않는다.
    pub disable_updater: bool,
    /// `--disable-shutdown-check`: 지난번에 제대로 끝나지 않았어도 묻지 않는다.
    pub disable_shutdown_check: bool,
    /// `--safe-mode`: 따로 넣은 플러그인, 스크립트, 원격 조종 없이 켠다.
    pub safe_mode: bool,
    /// `--only-bundled-plugins`: 딸려 온 플러그인만 불러온다.
    pub only_bundled_plugins: bool,
    /// `--after <pid>`: 이 프로세스가 끝난 뒤에 켠다. "다시 시작"이 스스로 붙이는 값이라 OBS 에는 없다.
    pub after: Option<u32>,
    /// 알아보지 못한 인자. 기록에만 남긴다.
    pub unknown: Vec<String>,
}

/// 실행 인자를 읽는다(프로그램 이름은 빼고 넘긴다). 값이 따르는 인자는 `--scene 이름` 과
/// `--scene=이름` 둘 다 받는다. 모르는 인자는 무시한다(OBS 에만 있는 것을 적어도 켜지게).
pub fn parse(args: impl IntoIterator<Item = String>) -> Launch {
    let mut out = Launch::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name.to_string(), Some(value.to_string())),
            _ => (arg.clone(), None),
        };
        // 값이 따르는 인자: `=` 뒤에 붙어 있지 않으면 다음 인자가 값이다.
        let mut value = || inline.clone().or_else(|| args.next()).filter(|v| !v.trim().is_empty());
        match name.as_str() {
            "--startstreaming" => out.start_streaming = true,
            "--startrecording" => out.start_recording = true,
            "--startvirtualcam" => out.start_virtualcam = true,
            "--startreplaybuffer" => out.start_replaybuffer = true,
            "--scene" => out.scene = value(),
            "--collection" => out.collection = value(),
            "--profile" => out.profile = value(),
            "--studio-mode" => out.studio_mode = true,
            "--minimize-to-tray" => out.minimize_to_tray = true,
            "--disable-updater" => out.disable_updater = true,
            "--disable-shutdown-check" => out.disable_shutdown_check = true,
            "--safe-mode" => out.safe_mode = true,
            "--only-bundled-plugins" => out.only_bundled_plugins = true,
            "--after" => out.after = value().and_then(|v| v.parse().ok()),
            _ => out.unknown.push(arg),
        }
    }
    out
}

static LAUNCH: OnceLock<Launch> = OnceLock::new();

/// 이번 실행의 인자를 적어 둔다. 한 번만 먹는다.
pub fn set(launch: Launch) {
    let _ = LAUNCH.set(launch);
}

/// 이번 실행의 인자. 적어 둔 적이 없으면(시험) 모두 꺼짐이다.
pub fn get() -> &'static Launch {
    static EMPTY: OnceLock<Launch> = OnceLock::new();
    LAUNCH.get().unwrap_or_else(|| EMPTY.get_or_init(Launch::default))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Launch {
        parse(args.iter().map(|a| a.to_string()))
    }

    #[test]
    fn nothing_means_everything_off() {
        assert_eq!(read(&[]), Launch::default());
    }

    #[test]
    fn reads_flags_with_obs_names() {
        let got = read(&[
            "--startstreaming", "--startrecording", "--startvirtualcam", "--startreplaybuffer", "--studio-mode",
            "--minimize-to-tray", "--disable-updater", "--disable-shutdown-check", "--safe-mode", "--only-bundled-plugins",
        ]);
        assert!(got.start_streaming && got.start_recording && got.start_virtualcam && got.start_replaybuffer);
        assert!(got.studio_mode && got.minimize_to_tray && got.disable_updater && got.disable_shutdown_check);
        assert!(got.safe_mode && got.only_bundled_plugins);
        assert!(got.unknown.is_empty());
    }

    #[test]
    fn reads_values_in_both_shapes() {
        let got = read(&["--scene", "게임 화면", "--collection=방송 묶음", "--profile", "고화질"]);
        assert_eq!(got.scene.as_deref(), Some("게임 화면"));
        assert_eq!(got.collection.as_deref(), Some("방송 묶음"));
        assert_eq!(got.profile.as_deref(), Some("고화질"));
        // 값에 `=` 가 들어 있어도 첫 `=` 에서만 나눈다.
        assert_eq!(read(&["--scene=a=b"]).scene.as_deref(), Some("a=b"));
    }

    #[test]
    fn missing_value_is_none() {
        assert_eq!(read(&["--scene"]).scene, None);
        assert_eq!(read(&["--profile="]).profile, None);
        assert_eq!(read(&["--after", "글자"]).after, None);
        assert_eq!(read(&["--after", "4242"]).after, Some(4242));
    }

    #[test]
    fn unknown_arguments_are_kept_aside() {
        let got = read(&["--portable", "--startrecording", "파일.json", "--verbose"]);
        assert!(got.start_recording);
        assert_eq!(got.unknown, ["--portable", "파일.json", "--verbose"]);
    }
}
