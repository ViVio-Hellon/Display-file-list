/*
  画面の心拍と接続断の表示 (基盤仕様書 2.9・連携契約 v1 §10)

  - 一定間隔で POST /api/alive。返事が無ければ帯を出す(黙って固まって見えるのを防ぐ)
  - 合図には画面の番号・順番・「裏にあるか」を付ける。裏のタブはブラウザが休ませて合図が止まるので、アプリは長く待つ
  - 画面を閉じたら sendBeacon で /api/bye。アプリは少し待ってから終わる(再読込なら新しい画面の合図が来る)
  - 閉じたと伝えた番号は二度と使わない。「戻る」で戻ってきたときは、新しい番号を名乗る
*/
const seconds = Number(document.querySelector('meta[name="heartbeat-seconds"]').content) || 20;
const KEY = "filelist-page";

function newPage() {
  return Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, "0")).join("");
}

// ブラウザに捨てられたタブの読み直しなら、捨てられた画面の番号(閉じた合図を出せていない)
function discarded() {
  try { return document.wasDiscarded ? sessionStorage.getItem(KEY) || "" : ""; } catch (e) { return ""; }
}

export function startHeartbeat(onState) {
  const replaces = discarded();
  let page, seq, closed;
  function open() {
    page = newPage(); seq = 0; closed = false;
    try { sessionStorage.setItem(KEY, page); } catch (e) { /* 何もしない */ }
  }
  const signal = () => JSON.stringify({ page, seq: ++seq, hidden: document.hidden, replaces });
  // 休む前・閉じる前に確実に届ける
  function beacon(path) {
    try { navigator.sendBeacon(path, new Blob([signal()], { type: "application/json" })); } catch (e) { /* 何もしない */ }
  }

  let online = true;
  async function beat() {
    if (closed) return;
    let ok = false;
    try {
      const res = await fetch("/api/alive", { method: "POST", headers: { "Content-Type": "application/json" }, body: signal() });
      ok = res.ok;
    } catch (e) { ok = false; }
    if (ok !== online) { online = ok; onState(ok); }
  }
  open();
  beat();
  setInterval(beat, seconds * 1000);
  document.addEventListener("visibilitychange", () => {
    if (closed) return;
    // 裏に回っていたタブが戻ったときは、すぐに確かめる
    if (document.hidden) beacon("/api/alive"); else beat();
  });
  window.addEventListener("pagehide", () => {
    if (closed) return;
    closed = true;
    beacon("/api/bye");
  });
  window.addEventListener("pageshow", (e) => {
    if (e.persisted) { open(); beat(); }
  });
}
