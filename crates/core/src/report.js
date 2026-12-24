(function () {
  "use strict";
  var D = JSON.parse(document.getElementById("data").textContent);
  var NS = "http://www.w3.org/2000/svg";
  function el(n, a, p) {
    var e = document.createElementNS(NS, n);
    for (var k in a) e.setAttribute(k, a[k]);
    if (p) p.appendChild(e);
    return e;
  }
  function h(n, c, p, t) {
    var e = document.createElement(n);
    if (c) e.className = c;
    if (t !== undefined) e.textContent = t;
    if (p) p.appendChild(e);
    return e;
  }
  function clock(ms) {
    var s = Math.floor(Math.abs(ms) / 1000), z = function (n) { return (n < 10 ? "0" : "") + n; };
    var t = s >= 3600 ? Math.floor(s / 3600) + ":" + z(Math.floor(s / 60) % 60) + ":" + z(s % 60) : Math.floor(s / 60) + ":" + z(s % 60);
    return ms < 0 ? "-" + t : t;
  }
  function step(max, n) {
    var r = max / n, p = Math.pow(10, Math.floor(Math.log(r) / Math.LN10)), q = r / p;
    return (q <= 1 ? 1 : q <= 2 ? 2 : q <= 5 ? 5 : 10) * p;
  }
  function tstep(ms, n) {
    var c = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 14400], s = ms / 1000 / n;
    for (var i = 0; i < c.length; i++) if (c[i] >= s) return c[i] * 1000;
    return 28800000;
  }
  function num(v) {
    var a = Math.abs(v);
    return a >= 1000 ? Math.round(v).toLocaleString("en-US") : a >= 100 ? v.toFixed(0) : a >= 10 ? v.toFixed(1) : v.toFixed(2);
  }
  function near(t, x) {
    var a = 0, b = t.length - 1;
    while (b - a > 1) { var m = (a + b) >> 1; if (t[m] <= x) a = m; else b = m; }
    return Math.abs(t[a] - x) <= Math.abs(t[b] - x) ? a : b;
  }
  function scene(ms) {
    for (var i = 0; i < D.scenes.length; i++) if (ms >= D.scenes[i].start && ms <= D.scenes[i].end) return D.scenes[i].label;
    return "";
  }
  // 每個像素欄只畫首、最小、最大、末四點，尖峰不會因縮圖消失
  function path(t, v, X, Y) {
    var out = "", pen = false, prev = null, col = null, c;
    function flush() {
      if (!col) return;
      var pts = [col.first, col.lo, col.hi, col.last].sort(function (a, b) { return a[0] - b[0]; });
      for (var j = 0; j < pts.length; j++) {
        if (j && pts[j][0] === pts[j - 1][0]) continue;
        out += (pen ? "L" : "M") + X(pts[j][0]).toFixed(1) + " " + Y(pts[j][1]).toFixed(1);
        pen = true;
      }
      col = null;
    }
    for (var i = 0; i < t.length; i++) {
      if (v[i] === null || (prev !== null && t[i] - prev > D.gap)) { flush(); pen = false; }
      if (v[i] === null) { prev = null; continue; }
      c = Math.floor(X(t[i]));
      var p = [t[i], v[i]];
      // 前後都沒有資料的孤立點，畫成短線才看得到
      if (!pen && !col && (i + 1 >= t.length || v[i + 1] === null)) { out += "M" + (X(t[i]) - 1).toFixed(1) + " " + Y(v[i]).toFixed(1) + "h2"; prev = null; continue; }
      if (col && col.c === c) { if (v[i] < col.lo[1]) col.lo = p; if (v[i] > col.hi[1]) col.hi = p; col.last = p; }
      else { flush(); col = { c: c, first: p, lo: p, hi: p, last: p }; }
      prev = t[i];
    }
    flush();
    return out;
  }
  function draw(box, chart) {
    var W = Math.max(280, box.clientWidth), H = 240, L = 48, R = 8, T = 22, B = 24;
    var S = chart.series, lo = Infinity, hi = -Infinity, max = 0, i;
    S.forEach(function (s) {
      var t = D.times[s.t], v = D.data[s.key];
      lo = Math.min(lo, t[0]); hi = Math.max(hi, t[t.length - 1]);
      for (var k = 0; k < v.length; k++) if (v[k] !== null && v[k] > max) max = v[k];
    });
    if (hi <= lo) hi = lo + 1000;
    if (max <= 0) max = 1;
    var st = step(max, 4), top = Math.ceil(max / st - 1e-9) * st;
    var X = function (t) { return L + (t - lo) / (hi - lo) * (W - L - R); };
    var Y = function (v) { return H - B - v / top * (H - T - B); };
    box.textContent = "";
    if (chart.legend) {
      var lg = h("div", "legend", box);
      S.forEach(function (s) { var x = h("span", "", lg); h("i", "key", x).style.background = "var(--s" + s.slot + ")"; x.appendChild(document.createTextNode(s.name)); });
    }
    var wrap = h("div", "", box); wrap.style.position = "relative";
    var svg = el("svg", { viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": chart.title + "（" + chart.unit + "）" }, wrap);
    D.scenes.forEach(function (c) {
      if (c.phase === "game") return;
      el("rect", { x: X(c.start), y: T, width: Math.max(1, X(c.end) - X(c.start)), height: H - T - B, fill: "var(--shade)" }, svg);
    });
    for (i = 0; i * st <= top + st / 1e6; i++) {
      el("line", { x1: L, x2: W - R, y1: Y(i * st), y2: Y(i * st), stroke: "var(--line)" }, svg);
      el("text", { x: L - 8, y: Y(i * st) + 4, "text-anchor": "end" }, svg).textContent = st < 0.1 ? (i * st).toFixed(2) : st < 1 ? (i * st).toFixed(1) : (i * st).toLocaleString("en-US");
    }
    var ts = tstep(hi - lo, W / 110);
    for (var q = Math.ceil(lo / ts) * ts; q <= hi; q += ts) {
      var x = X(q);
      el("text", { x: x, y: H - 6, "text-anchor": x < L + 20 ? "start" : x > W - 30 ? "end" : "middle" }, svg).textContent = clock(q);
    }
    var free = -1;
    D.scenes.forEach(function (c, n) {
      var a = X(c.start), t;
      if (n) el("line", { x1: a, x2: a, y1: T - 6, y2: H - B, stroke: "var(--ink2)", "stroke-width": 1, opacity: 0.45 }, svg);
      t = el("text", { x: a + 3, y: T - 8 }, svg); t.textContent = c.label;
      var w = t.getComputedTextLength();
      // 放不下就不畫，完整名稱在提示框與場景表
      if (a + 3 < free || w > X(c.end) - a + (n + 1 < D.scenes.length ? 0 : R)) svg.removeChild(t); else free = a + w + 11;
    });
    S.forEach(function (s) {
      el("path", { d: path(D.times[s.t], D.data[s.key], X, Y), fill: "none", stroke: "var(--s" + s.slot + ")", "stroke-width": 2, "stroke-linejoin": "round", "stroke-linecap": "round" }, svg);
    });
    var cross = el("line", { y1: T, y2: H - B, stroke: "var(--ink2)", visibility: "hidden" }, svg), tip = null;
    var base = D.times[S[0].t], cur = base.length - 1;
    function show(ms) {
      cur = near(base, ms); ms = base[cur];
      var px = X(ms);
      cross.setAttribute("x1", px); cross.setAttribute("x2", px); cross.setAttribute("visibility", "visible");
      if (tip) tip.remove();
      tip = h("div", "tip", wrap); tip.setAttribute("role", "status");
      var sc = scene(ms);
      h("div", "", tip, clock(ms) + (sc ? "　" + sc : ""));
      S.forEach(function (s) {
        var t = D.times[s.t], k = near(t, ms), v = Math.abs(t[k] - ms) <= D.gap ? D.data[s.key][k] : null;
        var r = h("div", "", tip); h("i", "key", r).style.background = "var(--s" + s.slot + ")";
        h("b", "", r, v === null ? "unavailable" : num(v) + " " + chart.unit); h("span", "", r, s.name);
      });
      var w = tip.offsetWidth, scale = wrap.clientWidth / W, at = px * scale;
      tip.style.left = Math.max(0, at + w + 12 > wrap.clientWidth ? at - w - 12 : at + 12) + "px";
    }
    function hide() { cross.setAttribute("visibility", "hidden"); if (tip) { tip.remove(); tip = null; } }
    svg.addEventListener("pointermove", function (e) {
      var b = svg.getBoundingClientRect(), u = (e.clientX - b.left) / b.width * W;
      show(lo + (u - L) / (W - L - R) * (hi - lo));
    });
    svg.addEventListener("pointerleave", hide);
    box.tabIndex = 0;
    box.setAttribute("role", "group");
    box.setAttribute("aria-label", chart.title + "，按左右方向鍵讀取數值");
    box.onfocus = function () { if (box.matches(":focus-visible")) show(base[cur]); };
    box.onblur = hide;
    box.onkeydown = function (e) {
      var d = { ArrowLeft: -1, ArrowRight: 1, PageUp: -60, PageDown: 60 }[e.key];
      if (!d) return;
      e.preventDefault();
      show(base[Math.max(0, Math.min(base.length - 1, cur + d))]);
    };
  }
  var boxes = Array.prototype.slice.call(document.querySelectorAll("[data-chart]"));
  function all() { boxes.forEach(function (b) { draw(b, D.charts[+b.getAttribute("data-chart")]); }); }
  all();
  var last = document.body.clientWidth, timer;
  window.addEventListener("resize", function () {
    clearTimeout(timer);
    timer = setTimeout(function () { if (document.body.clientWidth !== last) { last = document.body.clientWidth; all(); } }, 120);
  });
})();
