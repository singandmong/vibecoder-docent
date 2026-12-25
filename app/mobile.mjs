// Only viewport geometry is shared with mobile layout, never an extra session stream.
const viewport = window.visualViewport;
function resizeViewport() {
  if (matchMedia("(max-width:760px)").matches && (!viewport || viewport.scale === 1)) {
    document.documentElement.style.setProperty("--mobile-height", `${viewport?.height ?? innerHeight}px`);
  }
}
viewport?.addEventListener("resize", resizeViewport);
window.addEventListener("resize", resizeViewport);
resizeViewport();

/** 연결 안내, 홈 화면 설치 안내, 서비스 워커 등록. t 는 지금 언어의 화면 글(ADR 0095)이라 index.html 이 t 를 만든 뒤 부른다. */
export function initMobile(t) {
  const notice = document.querySelector("#connectionNotice");
  const connectionChanged = () => {
    notice.hidden = navigator.onLine;
    notice.textContent = navigator.onLine ? "" : t("web.mobile.offline");
  };
  window.addEventListener("online", connectionChanged);
  window.addEventListener("offline", connectionChanged);
  connectionChanged();

  const install = document.querySelector("#installApp");
  // 방법은 ⓘ 안에, 지금 알아야 할 결과와 실패는 줄 아래에 둔다(ADR 0163).
  const help = document.querySelector("#installHelp"), status = document.querySelector("#installStatus");
  let installPrompt;
  window.addEventListener("beforeinstallprompt", (event) => {
    event.preventDefault(); installPrompt = event; install.hidden = false;
  });
  install.addEventListener("click", async () => {
    if (!installPrompt) return;
    const prompt = installPrompt; installPrompt = null; install.hidden = true;
    try { await prompt.prompt(); await prompt.userChoice; }
    catch { status.textContent = t("web.mobile.install_menu"); }
  });
  window.addEventListener("appinstalled", () => { install.hidden = true; status.textContent = t("web.mobile.installed"); });
  if (!window.isSecureContext) help.textContent = t("web.mobile.need_https");
  else if (matchMedia("(display-mode: standalone)").matches || navigator.standalone) help.textContent = t("web.mobile.standalone");
  else help.textContent = t("web.mobile.how");
  if ("serviceWorker" in navigator && window.isSecureContext) {
    navigator.serviceWorker.register("/sw.js", { scope: "/", updateViaCache: "none" }).catch(() => {
      status.textContent = t("web.mobile.sw_failed");
    });
  }
}
