// 선으로 그린 작은 아이콘(24×24). `.mini svg` 스타일을 그대로 쓴다.
const PATHS = {
  broadcast: "M8 7a6 6 0 0 0 0 10M16 7a6 6 0 0 1 0 10M5 4a10 10 0 0 0 0 16M19 4a10 10 0 0 1 0 16M14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0",
  link: "M9 15l6-6M10 7l3-3a5 5 0 0 1 7 7l-3 3M14 17l-3 3a5 5 0 0 1-7-7l3-3",
  spark: "M10 4l2.5 7L19 14l-6.5 2.5L10 23l-2.5-6.5L1 14l6.5-3zM19 2v6M16 5h6",
  sliders: "M4 7h5M13 7h7M4 17h9M17 17h3M13 7a2 2 0 1 1-4 0 2 2 0 0 1 4 0M17 17a2 2 0 1 1-4 0 2 2 0 0 1 4 0",
  moon: "M21 14a9.5 9.5 0 0 1-11-11 9.4 9.4 0 1 0 11 11Z",
  sidebar: "M3 4h18v16H3zM15 4v16",
  restore: "M3 10a9 9 0 1 1 1 7M3 4v6h6M12 8v5l3 2",
  eye: "M2 12Q12 -4 22 12Q12 28 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
  hidden: "M3 3l18 18M2 12q5-7 12-6M6 8Q3 10 2 12q5 8 14 5M11 5q7-1 11 7l-3 3",
  locked: "M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0v3M12 14v3",
  unlocked: "M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0M12 14v3",
  volume: "M3 9h4l5-4v14l-5-4H3zM16 8q4 4 0 8M19 5q7 7 0 14",
  muted: "M3 9h4l5-4v14l-5-4H3zM16 9l6 6M16 15l6-6",
  undo: "M9 14L4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3",
  redo: "M15 14l5-5-5-5M20 9H10a6 6 0 0 0 0 12h3",
  copy: "M9 9h11v11H9zM5 15H4V4h11v1",
  paste: "M8 5H6v16h12V5h-2M9 3h6v4H9z",
  duplicate: "M8 8h12v12H8zM4 16V4h12M14 11v6M11 14h6",
  alignLeft: "M4 3v18M8 6h12v4H8zM8 14h7v4H8z",
  alignHCenter: "M12 3v18M5 6h14v4H5zM8 14h8v4H8z",
  alignRight: "M20 3v18M4 6h12v4H4zM9 14h7v4H9z",
  alignTop: "M3 4h18M6 8h4v12H6zM14 8h4v7h-4z",
  alignVCenter: "M3 12h18M6 5h4v14H6zM14 8h4v8h-4z",
  alignBottom: "M3 20h18M6 4h4v12H6zM14 9h4v7h-4z",
  distH: "M4 3v18M20 3v18M10 7h4v10h-4z",
  distV: "M3 4h18M3 20h18M7 10h10v4H7z",
  safe: "M3 5h18v14H3zM7 8.5h10v7H7z",
  camera: "M3 8h4l2-3h6l2 3h4v11H3zM15.5 13a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0",
  monitor: "M3 5h18v12H3zM9 21h6M12 17v4",
  group: "M3 7h7l2 2h9v10H3z",
  swap: "M4 8h13l-3-3M20 16H7l3 3",
  chevRight: "M9 6l6 6-6 6",
  chevDown: "M6 9l6 6 6-6",
  play: "M7 5l12 7-12 7z",
  pause: "M8 5v14M16 5v14",
  stop: "M6 6h12v12H6z",
  restart: "M6 5v14M19 5L9 12l10 7z",
  next: "M5 5l10 7-10 7zM18 5v14",
};

export function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(svg.namespaceURI, "path");
  path.setAttribute("d", PATHS[name] ?? "");
  svg.append(path);
  return svg;
}

/** `data-icon` 이 붙은 빈 단추에 아이콘을 넣는다. */
export function fillIcons(root = document) {
  for (const node of root.querySelectorAll("[data-icon]")) {
    if (!node.firstChild) node.append(icon(node.dataset.icon));
  }
}
