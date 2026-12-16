// 유케 오버레이 목록(유케 v1.8.943 기준).
// 유케가 켜져 있으면 http://localhost:18191/overlay/<file>?page=<page> 로 열린다.
// 여러 화면이 같은 파일을 쓰는 경우가 있어 page 로 구분한다.
export const YUKKE_ORIGIN = "http://localhost:18191";

export const YUKKE_OVERLAYS = [
  ["chat", "채팅창", "unified-chat"],
  ["alert", "시그니처 알림", "donation-alert"],
  ["roulette", "룰렛 후원", "donation-alert"],
  ["goal", "목표치그래프", "point-gauge"],
  ["subtitle", "후원 랭킹", "donation-subtitle"],
  ["viewer", "시청자수", "viewer-count"],
  ["notice", "공지", "led-board"],
  ["board", "전광판", "led-board"],
  ["textsub", "텍스트 자막", "text-subtitle"],
  ["countdown", "카운트다운 타이머", "countdown"],
  ["timer", "타이머", "led-board"],
  ["thankboard", "감사 이미지", "thank-board"],
  ["sigsteal", "시그 강탈", "sig-steal"],
  ["tooneffect", "노블레스·VIP 화면 효과", "toonation-effect"],
  ["wheel", "돌림판", "wheel"],
  ["vip", "큰손 입장", "vip-alert"],
  ["like", "좋아요 알림", "top-liker"],
  ["wishlist", "위시리스트", "wishlist"],
  ["vs", "VS 게이지", "vs-gauge"],
  ["bingo", "시그니처 빙고판", "bingo"],
  ["marble", "시그마블", "marble"],
  ["vote", "투표", "vote"],
  ["ending", "엔딩 크레딧", "ending-credits"],
  ["excel", "엑셀 순위표", "excel-board"],
  ["excelgame", "엑셀 순위표(게임용)", "excel-board"],
  ["bankrank", "계좌 랭킹", "rank-bank"],
  ["webrank", "웹후원 랭킹", "rank-web"],
  ["topdonor", "한방 최고 후원자", "top-donor"],
  ["rotator", "순위판 로테이터", "rotator"],
  ["donorrank", "통합후원랭킹", "donor-rank"],
  ["personalscore", "개인 목표판", "personal-score"],
  ["personaltable", "개인 점수표", "personal-table"],
  ["jackpot", "잭팟", "jackpot"],
  ["treasure", "보물상자 터트리기", "treasure"],
  ["letters", "글자 모으기", "letters"],
  ["pickup", "줍줍", "pickup-pool"],
  ["leavewar", "퇴근전쟁", "leave-war"],
  ["stagemon", "무대 모니터", "stage-monitor"],
  ["sigqueue", "시그니처 대기열", "sig-queue"],
  ["sighunt", "시그헌터", "sig-hunter"],
  ["score", "대전 점수", "scoreboard"],
  ["banner", "홍보 배너", "banner"],
  ["panic", "긴급 음소거", "blind-screen"],
].map(([page, name, file]) => ({ page, name, file }));

export function yukkeUrl(overlay) {
  return `${YUKKE_ORIGIN}/overlay/${overlay.file}?page=${overlay.page}`;
}
