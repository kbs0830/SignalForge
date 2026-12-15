// 簡報控制：換頁、縮放、備註、全螢幕、網址 hash 記頁數
(function () {
  var stage = document.getElementById("stage");
  var slides = Array.prototype.slice.call(stage.querySelectorAll(".slide"));
  var bar = document.getElementById("bar");
  var notesBox = document.getElementById("notes");
  var total = slides.length;
  var cur = 0;

  // 頁碼
  slides.forEach(function (s, i) {
    var pg = s.querySelector(".pg");
    if (pg) pg.textContent = i + 1 + " / " + total;
  });

  // 等比縮放，置中，不足的地方是黑邊
  function fit() {
    var s = Math.min(window.innerWidth / 1920, window.innerHeight / 1080);
    stage.style.transform =
      "translate(" + (-960 * s) + "px," + (-540 * s) + "px) scale(" + s + ")";
  }

  function readHash() {
    var n = parseInt(location.hash.replace("#", ""), 10);
    if (isNaN(n)) return 0;
    return Math.max(0, Math.min(total - 1, n - 1));
  }

  function show(i, fromHash) {
    cur = Math.max(0, Math.min(total - 1, i));
    slides.forEach(function (s, k) {
      s.classList.toggle("on", k === cur);
    });
    bar.style.width = ((cur + 1) / total) * 100 + "%";
    var note = slides[cur].querySelector(".notes");
    var title = slides[cur].querySelector("h1");
    notesBox.innerHTML =
      "<h4>講者備註　第 " + (cur + 1) + " 張　" + (title ? title.textContent : "") + "</h4>" +
      (note ? note.innerHTML : "<p>這一張沒有備註</p>");
    if (!fromHash) history.replaceState(null, "", "#" + (cur + 1));
  }

  function next() { if (cur < total - 1) show(cur + 1); }
  function prev() { if (cur > 0) show(cur - 1); }

  document.addEventListener("keydown", function (e) {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    switch (e.key) {
      case "ArrowRight": case "ArrowDown": case "PageDown": case " ": case "Enter":
        e.preventDefault(); next(); break;
      case "ArrowLeft": case "ArrowUp": case "PageUp": case "Backspace":
        e.preventDefault(); prev(); break;
      case "Home": e.preventDefault(); show(0); break;
      case "End": e.preventDefault(); show(total - 1); break;
      case "s": case "S": document.body.classList.toggle("show-notes"); break;
      case "f": case "F":
        if (document.fullscreenElement) document.exitFullscreen();
        else if (document.documentElement.requestFullscreen) document.documentElement.requestFullscreen();
        break;
    }
  });

  // 點擊：左側 1/4 上一頁，其餘下一頁
  document.addEventListener("click", function (e) {
    if (e.target.closest("a, button, #notes")) return;
    if (e.clientX < window.innerWidth / 4) prev(); else next();
  });

  // 觸控滑動
  var tx = null, ty = null;
  document.addEventListener("touchstart", function (e) {
    tx = e.touches[0].clientX; ty = e.touches[0].clientY;
  }, { passive: true });
  document.addEventListener("touchend", function (e) {
    if (tx === null) return;
    var dx = e.changedTouches[0].clientX - tx;
    var dy = e.changedTouches[0].clientY - ty;
    tx = null;
    if (Math.abs(dx) > 50 && Math.abs(dx) > Math.abs(dy)) {
      if (dx < 0) next(); else prev();
    }
  }, { passive: true });

  window.addEventListener("hashchange", function () { show(readHash(), true); });
  window.addEventListener("resize", fit);
  fit();
  show(readHash(), true);

  // 開頭提示按鍵，幾秒後淡出
  document.body.classList.add("hint");
  setTimeout(function () { document.body.classList.remove("hint"); }, 4000);
})();
