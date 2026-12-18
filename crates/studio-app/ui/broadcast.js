// 방송 점검은 실제 출력 장면과 켜진 대상만 기준으로 한다.
export function inspectBroadcast(snap, targets, prefs, signals) {
  const enabled = targets.filter(t => t.enabled);
  const errors = [];
  const warnings = [];
  const destinations = [];
  const layouts = new Set();
  if (!enabled.length) errors.push("송출 대상을 한 곳 이상 켜 주세요.");
  for (const t of enabled) {
    let host = "Streamlabs에서 확인";
    if (!t.streamlabs) {
      try {
        const url = new URL(t.server);
        if (!["rtmp:", "rtmps:", "srt:", "rist:", "http:", "https:"].includes(url.protocol) || !url.hostname) throw new Error();
        host = url.hostname;
      } catch {
        host = "";
        errors.push(t.name + "의 서버 주소를 확인하세요.");
      }
    }
    // 키가 꼭 있어야 하는 것은 RTMP 뿐이다. SRT·RIST·WHIP 은 받는 쪽에 따라 비워도 된다.
    if (!t.streamlabs && t.needs_key !== false && !t.has_key) errors.push(t.name + "에 스트림 키가 없습니다.");
    const vertical = !t.fixed && t.layout === "vertical";
    const video = t.fixed ? snap.fixed_size ?? snap.video : vertical ? snap.vertical : snap.video;
    if (!video) errors.push(t.name + "에 필요한 세로 화면이 꺼져 있습니다.");
    if (t.fixed && !snap.fixed_sources?.length) errors.push("출력 장면에서 TikTok에 표시할 소스를 켜 주세요.");
    if (!t.fixed && video && !layouts.has(t.layout) && !(vertical ? snap.vertical_visible : snap.main_visible)) {
      warnings.push((vertical ? "세로" : "기본") + " 출력에 표시 중인 영상 소스가 없습니다.");
    }
    if (!t.fixed) layouts.add(t.layout);
    destinations.push({
      name: t.name + (t.fixed ? " · 장면 연동" : ""), host, size: video ? video.width + "×" + video.height : "세로 꺼짐",
      kbps: (vertical ? prefs.vertical_video_kbps ?? prefs.stream_video_kbps : prefs.stream_video_kbps) + prefs.stream_audio_kbps,
    });
  }
  const audible = snap.audio.filter(a => a.active !== false && !a.muted && a.db > -60 && a.monitoring !== 1);
  if (!audible.length) {
    warnings.push("방송으로 내보낼 소리가 모두 꺼져 있거나 장치가 없습니다.");
  } else if (signals) {
    if (audible.every(a => signals.get(a.uuid)?.silent)) {
      warnings.push("최근 5초 동안 오디오 신호가 감지되지 않았습니다. 믹서를 확인하세요.");
    }
    for (const a of audible) {
      if (signals.get(a.uuid)?.hot) warnings.push(a.name + "의 피크가 0 dB에 가깝습니다. 음량을 확인하세요.");
    }
  }
  if (snap.program != null && snap.program !== snap.current) {
    warnings.push("대기 장면은 전환을 눌러야 송출됩니다.");
  }
  return {
    errors, warnings, destinations,
    scene: snap.scenes[snap.program ?? snap.current],
    kbps: destinations.reduce((sum, d) => sum + d.kbps, 0),
  };
}

export function clock(seconds) {
  return [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60]
    .map(n => String(n).padStart(2, "0")).join(":");
}

export function outputStatus(snap, targets) {
  if (!snap.streaming) return snap.recording ? "로컬 녹화" : "송출 대기";
  if (snap.live.some(l => l.state === "reconnecting")) return "다시 연결 중";
  // 송출 지연을 걸어 두면 그 시간만큼 기다린 뒤에 실제로 나간다.
  if (snap.live.some(l => l.state === "waiting")) return "송출 지연 대기 중";
  if (streamlabsOutput(snap)) return snap.live.length > 1 ? snap.live.length + "곳 동시송출 중" : "Streamlabs 송출 중";
  if (snap.live.length < targets.filter(t => t.enabled).length) return "일부 연결 실패";
  return "송출 중";
}
// 사용자가 켜 둔 수동 대상이 있으면 기본 송출 버튼의 동작을 바꾸지 않는다.
export function offerTikTok(available, targets) {
  return !!available && !targets.some(t => t.enabled);
}

export function streamlabsOutput(snap) {
  return snap.live?.find(l => l.id === "streamlabs-session");
}
