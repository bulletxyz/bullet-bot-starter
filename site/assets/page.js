// Populates optional Claude deep-links and copy-to-clipboard button without redirecting on page load.
(function () {
  var box = document.getElementById("prompt");
  if (!box) return;
  var prompt = box.value.trim();
  var q = encodeURIComponent(prompt);
  var app = "claude://code/new?q=" + q;

  var openApp = document.getElementById("open-app");
  if (openApp) openApp.href = app;
  var openWeb = document.getElementById("open-web");
  if (openWeb) openWeb.href = "https://claude.ai/code?q=" + q;

  box.value = prompt;
  var fit = function () { box.style.height = "auto"; box.style.height = box.scrollHeight + 2 + "px"; };
  fit();
  window.addEventListener("resize", fit);

  var copy = document.getElementById("copy");
  if (!copy) return;
  var icon = function (done) {
    copy.querySelector("path").setAttribute("d", done ? "M5 12.5l4.5 4.5L19 7.5" : "M9 9h10v10H9zM5 15V5h10");
    copy.classList.toggle("done", done);
    copy.setAttribute("aria-label", done ? "Copied" : "Copy");
  };
  copy.addEventListener("click", async function () {
    try {
      if (!navigator.clipboard) throw new Error("no clipboard");
      await navigator.clipboard.writeText(prompt);
    } catch (_) {
      box.focus();
      box.select();
      return;
    }
    icon(true);
    setTimeout(function () { icon(false); }, 2000);
  });
})();
