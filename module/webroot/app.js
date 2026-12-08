(function () {
  "use strict";

  const CTL = "/data/adb/modules/autocut_advan_x1/bin/autocutctl";
  const hasKsu = typeof window.ksu !== "undefined" && typeof window.ksu.exec === "function";

  let cbCounter = 0;
  let dirtyMain = false;
  let dirtyProt = false;
  let dirtySwitch = false;
  let selectedMode = "bypass";
  let lastState = null;

  // Fallback simulation state for desktop browser preview
  const mockState = {
    daemon_running: true,
    pid: 4210,
    timestamp: Math.floor(Date.now() / 1000),
    cut_active: false,
    cut_reason: "none",
    active_switch: "mtk_current_cmd",
    active_switch_supports_bypass: true,
    enforce_count: 0,
    device_model: "ADVAN X1 (Preview)",
    hardware: "mt6789",
    battery: {
      supply: "battery",
      capacity: 68,
      status: "Charging",
      health: "Good",
      temp_c: 35.4,
      voltage_mv: 4120,
      current_ma: 2850,
      power_mw: 11742,
      charge_full_mah: 5000,
      charge_design_mah: 5000,
      charger_online: true,
      charger_type: "USB_DCP",
      vbus_mv: 5040,
      has_vbus_sensor: true,
      is_plugged: true,
    },
    config: {
      enabled: true,
      stop_level: 80,
      resume_level: 75,
      cut_mode: "bypass",
      temp_protect: true,
      max_temp_c: 43.0,
      resume_temp_c: 39.0,
      max_voltage_mv: 0,
      switch: "auto",
      custom_switch_path: "",
      custom_enable_val: "1",
      custom_disable_val: "0",
      force_charge_once: false,
      manual_bypass: false,
      poll_interval_sec: 15,
      log_level: "info",
    },
  };

  function ksuExec(cmd) {
    return new Promise((resolve, reject) => {
      if (!hasKsu) {
        resolve(handleMockCommand(cmd));
        return;
      }
      const cbName = `autocut_cb_${Date.now()}_${++cbCounter}`;
      window[cbName] = (errno, stdout, stderr) => {
        delete window[cbName];
        resolve({
          errno: Number(errno),
          stdout: stdout || "",
          stderr: stderr || "",
        });
      };
      try {
        window.ksu.exec(cmd, "{}", cbName);
      } catch (err) {
        delete window[cbName];
        reject(err);
      }
    });
  }

  function showToast(msg) {
    if (hasKsu && typeof window.ksu.toast === "function") {
      try {
        window.ksu.toast(msg);
        return;
      } catch (_) {}
    }
    const el = document.getElementById("toast");
    el.textContent = msg;
    el.classList.remove("hidden");
    clearTimeout(el._timer);
    el._timer = setTimeout(() => el.classList.add("hidden"), 2600);
  }

  function handleMockCommand(cmd) {
    if (cmd.includes("status --json")) {
      recalcMockCut();
      return { errno: 0, stdout: JSON.stringify(mockState), stderr: "" };
    }
    if (cmd.includes("probe --json")) {
      return {
        errno: 0,
        stdout: JSON.stringify([
          {
            id: "mtk_current_cmd",
            description: "MediaTek mtk_charger proc interface (current_cmd + en_power_path)",
            primary_path: "/proc/mtk_battery_cmd/current_cmd",
            exists: true,
            writable: true,
            current_value: mockState.cut_active ? "0 1" : "0 0",
            supports_bypass: true,
            selected_by_auto: true,
          },
          {
            id: "mtk_master_charge_control",
            description: "MediaTek mtk-master-charger charge_control_limit",
            primary_path: "/sys/class/power_supply/mtk-master-charger/charge_control_limit",
            exists: true,
            writable: true,
            current_value: "0",
            supports_bypass: false,
            selected_by_auto: false,
          },
        ]),
        stderr: "",
      };
    }
    if (cmd.includes("test --json")) {
      return {
        errno: 0,
        stdout: JSON.stringify({
          recommended: "mtk_current_cmd",
          results: [
            {
              id: "mtk_current_cmd",
              primary_path: "/proc/mtk_battery_cmd/current_cmd",
              baseline_status: "Charging",
              baseline_current_ma: 2850,
              post_status: "Not charging",
              post_current_ma: 15,
              post_charger_online: true,
              outcome: "working_bypass",
              error: null,
            },
          ],
        }),
        stderr: "",
      };
    }
    if (cmd.includes(" log ")) {
      return {
        errno: 0,
        stdout: "2026-12-08 01:00:00Z [INFO] autocutd v1.0.0 started (Preview Mode)\n",
        stderr: "",
      };
    }
    if (cmd.includes("daemon start") || cmd.includes("daemon restart")) {
      mockState.daemon_running = true;
      return { errno: 0, stdout: "autocutd started", stderr: "" };
    }
    if (cmd.includes("daemon stop")) {
      mockState.daemon_running = false;
      mockState.cut_active = false;
      return { errno: 0, stdout: "autocutd stopped", stderr: "" };
    }
    if (cmd.includes(" once ")) {
      mockState.config.force_charge_once = cmd.endsWith(" on");
      recalcMockCut();
      return { errno: 0, stdout: "ok", stderr: "" };
    }
    if (cmd.includes(" bypass ")) {
      mockState.config.manual_bypass = cmd.endsWith(" on");
      recalcMockCut();
      return { errno: 0, stdout: "ok", stderr: "" };
    }
    if (cmd.includes(" config ")) {
      const tokens = cmd.split(/\s+/);
      for (const tok of tokens) {
        const eq = tok.indexOf("=");
        if (eq > 0) {
          const k = tok.slice(0, eq);
          const v = tok.slice(eq + 1).replace(/^'|'$/g, "");
          if (k === "enabled") mockState.config.enabled = v === "true";
          if (k === "stop_level") mockState.config.stop_level = parseInt(v, 10);
          if (k === "resume_level") mockState.config.resume_level = parseInt(v, 10);
          if (k === "cut_mode") mockState.config.cut_mode = v;
          if (k === "temp_protect") mockState.config.temp_protect = v === "true";
          if (k === "max_temp_c") mockState.config.max_temp_c = parseFloat(v);
          if (k === "resume_temp_c") mockState.config.resume_temp_c = parseFloat(v);
          if (k === "max_voltage_mv") mockState.config.max_voltage_mv = parseInt(v, 10);
          if (k === "switch") mockState.config.switch = v;
          if (k === "custom_switch_path") mockState.config.custom_switch_path = v;
          if (k === "custom_enable_val") mockState.config.custom_enable_val = v;
          if (k === "custom_disable_val") mockState.config.custom_disable_val = v;
        }
      }
      recalcMockCut();
      return { errno: 0, stdout: "ok", stderr: "" };
    }
    return { errno: 0, stdout: "", stderr: "" };
  }

  function recalcMockCut() {
    const c = mockState.config;
    const b = mockState.battery;
    if (!c.enabled || !mockState.daemon_running || c.force_charge_once) {
      mockState.cut_active = false;
      mockState.cut_reason = "none";
      b.status = "Charging";
      b.current_ma = 2850;
    } else if (c.manual_bypass || b.capacity >= c.stop_level) {
      mockState.cut_active = true;
      mockState.cut_reason = c.manual_bypass ? "manual_bypass" : "capacity_limit";
      b.status = "Not charging";
      b.current_ma = 12;
    } else {
      mockState.cut_active = false;
      mockState.cut_reason = "none";
      b.status = "Charging";
      b.current_ma = 2850;
    }
  }

  function shQuoteSafe(val) {
    if (!/^[a-zA-Z0-9_./:-]+$/.test(val)) {
      throw new Error("Karakter tidak valid pada input");
    }
    return `'${val}'`;
  }

  async function refreshStatus(forceFormSync) {
    try {
      const res = await ksuExec(`${CTL} status --json`);
      if (res.errno !== 0) {
        throw new Error(res.stderr || `exit ${res.errno}`);
      }
      const data = JSON.parse(res.stdout);
      lastState = data;
      renderStatus(data, Boolean(forceFormSync));
    } catch (err) {
      const pill = document.getElementById("daemon-pill");
      pill.textContent = "Error";
      pill.className = "pill pill-err";
      console.error("Failed to refresh status:", err);
    }
  }

  function renderStatus(data, forceSync) {
    const b = data.battery || {};
    const c = data.config || {};

    document.getElementById("device-subtitle").textContent =
      `${data.device_model || "Advan X1"} • ${data.hardware || "mt6789"}`;

    const daemonPill = document.getElementById("daemon-pill");
    if (data.daemon_running) {
      daemonPill.textContent = `Aktif • PID ${data.pid}`;
      daemonPill.className = "pill pill-ok";
    } else {
      daemonPill.textContent = "Daemon Mati";
      daemonPill.className = "pill pill-err";
    }

    const cap = Number(b.capacity ?? 0);
    document.getElementById("bat-capacity").textContent = `${cap}%`;
    document.getElementById("bat-health").textContent = b.health || "Good";
    document.getElementById("bat-status").textContent = b.status || "-";
    document.getElementById("chg-type").textContent = b.is_plugged ? (b.charger_type || "USB") : "Tidak Tercolok";
    document.getElementById("chg-vbus").textContent = b.vbus_mv != null ? `${b.vbus_mv} mV` : "n/a";
    document.getElementById("enforce-count").textContent = `${data.enforce_count ?? 0}x`;

    document.getElementById("tel-temp").textContent = `${Number(b.temp_c ?? 0).toFixed(1)} °C`;
    document.getElementById("tel-volt").textContent = `${(Number(b.voltage_mv ?? 0) / 1000).toFixed(2)} V`;
    document.getElementById("tel-curr").textContent = `${b.current_ma ?? 0} mA`;
    document.getElementById("tel-power").textContent = `${(Number(b.power_mw ?? 0) / 1000).toFixed(1)} W`;

    // Gauge update
    const circ = 2 * Math.PI * 50;
    const offset = circ * (1 - Math.max(0, Math.min(100, cap)) / 100);
    const arc = document.getElementById("gauge-arc");
    arc.style.strokeDashoffset = offset.toFixed(2);

    const stopPct = dirtyMain ? Number(document.getElementById("cfg-stop").value) : Number(c.stop_level ?? 80);
    const resPct = dirtyMain ? Number(document.getElementById("cfg-resume").value) : Number(c.resume_level ?? 75);
    placeMarker("marker-stop", stopPct);
    placeMarker("marker-resume", resPct);

    const badge = document.getElementById("state-badge");
    if (!b.is_plugged && !data.cut_active) {
      badge.textContent = "Tidak Tercolok";
      badge.className = "state-badge badge-muted";
      arc.style.stroke = "#64748b";
    } else if (data.cut_active) {
      if (data.cut_reason === "thermal_limit") {
        badge.textContent = "Proteksi Suhu Aktif";
        badge.className = "state-badge badge-thermal";
        arc.style.stroke = "#ef4444";
      } else if (data.cut_reason === "manual_bypass") {
        badge.textContent = "Bypass Gaming Aktif";
        badge.className = "state-badge badge-bypass";
        arc.style.stroke = "#38bdf8";
      } else if (data.cut_reason === "voltage_limit") {
        badge.textContent = "Batas Tegangan Aktif";
        badge.className = "state-badge badge-cut";
        arc.style.stroke = "#f59e0b";
      } else {
        badge.textContent = c.cut_mode === "bypass" ? "AutoCut (Bypass Aktif)" : "AutoCut (Putus Total)";
        badge.className = c.cut_mode === "bypass" ? "state-badge badge-bypass" : "state-badge badge-cut";
        arc.style.stroke = c.cut_mode === "bypass" ? "#38bdf8" : "#f59e0b";
      }
    } else if (c.force_charge_once) {
      badge.textContent = "Cas 100% Sekali";
      badge.className = "state-badge badge-charging";
      arc.style.stroke = "#22c55e";
    } else {
      badge.textContent = "Mengisi Daya";
      badge.className = "state-badge badge-charging";
      arc.style.stroke = "#22c55e";
    }

    // Quick Action buttons always reflect live config
    const mbBtn = document.getElementById("btn-manual-bypass");
    const mbSub = document.getElementById("sub-manual-bypass");
    if (c.manual_bypass) {
      mbBtn.classList.add("active");
      mbSub.textContent = "AKTIF — menahan daya di level saat ini (reset saat cabut)";
    } else {
      mbBtn.classList.remove("active");
      mbSub.textContent = "Nonaktif — tahan daya di level saat ini";
    }

    const foBtn = document.getElementById("btn-force-once");
    const foSub = document.getElementById("sub-force-once");
    if (c.force_charge_once) {
      foBtn.classList.add("active");
      foSub.textContent = "AKTIF — mengisi hingga 100% sampai kabel dicabut";
    } else {
      foBtn.classList.remove("active");
      foSub.textContent = "Nonaktif — abaikan batas hingga kabel dicabut";
    }

    // Active switch info
    const swPill = document.getElementById("active-switch-pill");
    swPill.textContent = data.active_switch || "tidak ada";
    swPill.className = data.active_switch ? "pill pill-info" : "pill pill-err";
    document.getElementById("switch-desc").textContent = data.active_switch
      ? `Node aktif: ${data.active_switch} (Dukungan Bypass: ${data.active_switch_supports_bypass ? "Ya" : "Tidak / Cut"})`
      : "Belum ada switch yang terdeteksi pada kernel ini.";

    // Sync editable controls unless user is currently editing them
    if (!dirtyMain || forceSync) {
      document.getElementById("cfg-enabled").checked = Boolean(c.enabled);
      document.getElementById("cfg-stop").value = String(c.stop_level ?? 80);
      document.getElementById("cfg-resume").value = String(c.resume_level ?? 75);
      setModeUI(c.cut_mode || "bypass");
      updateLimitVisuals();
      setMainDirty(false);
    }

    if (!dirtyProt || forceSync) {
      document.getElementById("cfg-temp-protect").checked = Boolean(c.temp_protect);
      document.getElementById("cfg-max-temp").value = String(c.max_temp_c ?? 43);
      document.getElementById("cfg-resume-temp").value = String(c.resume_temp_c ?? 39);
      document.getElementById("cfg-max-volt").value = String(c.max_voltage_mv ?? 0);
      updateTempVisuals();
      dirtyProt = false;
    }

    if (!dirtySwitch || forceSync) {
      const sel = document.getElementById("cfg-switch");
      if ([...sel.options].some((o) => o.value === c.switch)) {
        sel.value = c.switch;
      }
      document.getElementById("cfg-custom-path").value = c.custom_switch_path || "";
      document.getElementById("cfg-custom-en").value = c.custom_enable_val || "1";
      document.getElementById("cfg-custom-dis").value = c.custom_disable_val || "0";
      toggleCustomBox();
      dirtySwitch = false;
    }
  }

  function placeMarker(id, pct) {
    const el = document.getElementById(id);
    if (!el) return;
    const angle = (Math.max(0, Math.min(100, pct)) / 100) * 2 * Math.PI;
    const r = 50;
    const x = 60 + r * Math.cos(angle);
    const y = 60 + r * Math.sin(angle);
    el.setAttribute("cx", x.toFixed(2));
    el.setAttribute("cy", y.toFixed(2));
  }

  function setMainDirty(val) {
    dirtyMain = val;
    const btn = document.getElementById("btn-save-main");
    if (val) {
      btn.classList.add("dirty");
      btn.textContent = "Simpan Perubahan (Belum Diterapkan)";
    } else {
      btn.classList.remove("dirty");
      btn.textContent = "Simpan & Terapkan";
    }
  }

  function updateLimitVisuals() {
    const stopEl = document.getElementById("cfg-stop");
    const resEl = document.getElementById("cfg-resume");
    let stop = parseInt(stopEl.value, 10);
    let res = parseInt(resEl.value, 10);

    if (res >= stop) {
      res = Math.max(10, stop - 1);
      resEl.value = String(res);
    }
    resEl.max = String(Math.max(10, stop - 1));

    document.getElementById("val-stop").textContent = `${stop}%`;
    document.getElementById("val-resume").textContent = `${res}%`;

    document.getElementById("hyst-charge").style.width = `${res}%`;
    document.getElementById("hyst-hold").style.width = `${Math.max(0, stop - res)}%`;
    document.getElementById("hyst-cut").style.width = `${Math.max(0, 100 - stop)}%`;
    document.getElementById("hyst-desc").textContent =
      `Cas aktif ≤ ${res}% • Hold ${res}–${stop}% • Cut ≥ ${stop}%`;

    document.querySelectorAll(".preset-chip").forEach((chip) => {
      chip.classList.toggle("active", parseInt(chip.dataset.preset, 10) === stop);
    });
  }

  function setModeUI(mode) {
    selectedMode = mode === "cut" ? "cut" : "bypass";
    document.getElementById("mode-bypass").classList.toggle("active", selectedMode === "bypass");
    document.getElementById("mode-cut").classList.toggle("active", selectedMode === "cut");
    document.getElementById("mode-hint").textContent =
      selectedMode === "bypass"
        ? "Mode Bypass mempertahankan daya charger untuk sistem tanpa mengisi baterai — ideal saat bermain game agar suhu tetap dingin."
        : "Mode Full Cut memutus jalur pengisian sepenuhnya hingga baterai turun ke batas isi ulang (resume).";
  }

  function updateTempVisuals() {
    const maxEl = document.getElementById("cfg-max-temp");
    const resEl = document.getElementById("cfg-resume-temp");
    let maxT = parseFloat(maxEl.value);
    let resT = parseFloat(resEl.value);
    if (resT >= maxT) {
      resT = Math.max(25, maxT - 1);
      resEl.value = String(resT);
    }
    document.getElementById("val-max-temp").textContent = `${maxT.toFixed(1)} °C`;
    document.getElementById("val-resume-temp").textContent = `${resT.toFixed(1)} °C`;
  }

  function toggleCustomBox() {
    const isCustom = document.getElementById("cfg-switch").value === "custom";
    document.getElementById("custom-switch-box").classList.toggle("hidden", !isCustom);
  }

  async function saveMainConfig() {
    const enabled = document.getElementById("cfg-enabled").checked;
    const stop = Math.max(20, Math.min(99, parseInt(document.getElementById("cfg-stop").value, 10)));
    const resume = Math.max(10, Math.min(stop - 1, parseInt(document.getElementById("cfg-resume").value, 10)));
    const cmd = `${CTL} config enabled=${enabled} stop_level=${stop} resume_level=${resume} cut_mode=${selectedMode}`;
    const res = await ksuExec(cmd);
    if (res.errno === 0) {
      setMainDirty(false);
      showToast(`Batas disimpan: Cut ${stop}% / Resume ${resume}% (${selectedMode})`);
      await refreshStatus(true);
    } else {
      showToast(`Gagal menyimpan: ${res.stderr || res.stdout}`);
    }
  }

  async function saveProtectionConfig() {
    const tempProtect = document.getElementById("cfg-temp-protect").checked;
    const maxT = parseFloat(document.getElementById("cfg-max-temp").value);
    const resT = parseFloat(document.getElementById("cfg-resume-temp").value);
    let volt = parseInt(document.getElementById("cfg-max-volt").value || "0", 10);
    if (Number.isNaN(volt) || volt < 0) volt = 0;
    if (volt !== 0 && (volt < 3800 || volt > 4450)) {
      showToast("Batas tegangan harus 0 (mati) atau 3800–4450 mV");
      return;
    }
    const cmd = `${CTL} config temp_protect=${tempProtect} max_temp_c=${maxT.toFixed(1)} resume_temp_c=${resT.toFixed(1)} max_voltage_mv=${volt}`;
    const res = await ksuExec(cmd);
    if (res.errno === 0) {
      dirtyProt = false;
      showToast("Pengaturan proteksi suhu & tegangan disimpan");
      await refreshStatus(true);
    } else {
      showToast(`Gagal menyimpan: ${res.stderr || res.stdout}`);
    }
  }

  async function saveSwitchConfig() {
    const sw = document.getElementById("cfg-switch").value;
    let cmd = `${CTL} config switch=${shQuoteSafe(sw)}`;
    if (sw === "custom") {
      const path = document.getElementById("cfg-custom-path").value.trim();
      const en = document.getElementById("cfg-custom-en").value.trim();
      const dis = document.getElementById("cfg-custom-dis").value.trim();
      if (!(path.startsWith("/sys/") || path.startsWith("/proc/")) || path.includes("..")) {
        showToast("Path custom harus diawali /sys/ atau /proc/ tanpa '..'");
        return;
      }
      if (!en || !dis) {
        showToast("Nilai enable dan disable harus diisi");
        return;
      }
      cmd += ` custom_switch_path=${shQuoteSafe(path)} custom_enable_val=${shQuoteSafe(en)} custom_disable_val=${shQuoteSafe(dis)}`;
    }
    const res = await ksuExec(cmd);
    if (res.errno === 0) {
      dirtySwitch = false;
      showToast(`Switch diatur ke ${sw}`);
      await refreshStatus(true);
    } else {
      showToast(`Gagal mengatur switch: ${res.stderr || res.stdout}`);
    }
  }

  async function runProbe() {
    const out = document.getElementById("diag-output");
    out.classList.remove("hidden");
    out.textContent = "Memindai node kernel Advan X1...";
    const res = await ksuExec(`${CTL} probe --json`);
    if (res.errno !== 0) {
      out.textContent = `Gagal probe: ${res.stderr}`;
      return;
    }
    const items = JSON.parse(res.stdout).filter((i) => i.exists);
    if (items.length === 0) {
      out.textContent = "Tidak ada node charging switch yang ditemukan.";
      return;
    }
    out.innerHTML = items
      .map(
        (i) => `<div class="diag-item">
          <div><strong>${escapeHtml(i.id)}</strong> ${i.selected_by_auto ? '<span class="pill pill-ok">AUTO</span>' : ""}</div>
          <div class="diag-path">${escapeHtml(i.primary_path)}</div>
          <div>Writable: <strong>${i.writable ? "Ya" : "Tidak"}</strong> • Nilai: <code>${escapeHtml(i.current_value ?? "?")}</code> • Bypass: ${i.supports_bypass ? "Ya" : "Tidak"}</div>
        </div>`
      )
      .join("");
  }

  async function runLiveTest() {
    const out = document.getElementById("diag-output");
    out.classList.remove("hidden");
    out.textContent = "Menguji switch charging secara live (tunggu beberapa detik)...";
    const res = await ksuExec(`${CTL} test --json`);
    if (res.errno !== 0) {
      out.textContent = `Gagal uji live: ${res.stderr || res.stdout}`;
      return;
    }
    const payload = JSON.parse(res.stdout);
    const list = payload.results || [];
    if (list.length === 0) {
      out.textContent = "Tidak ada switch yang dapat diuji.";
      return;
    }
    let html = list
      .map(
        (r) => `<div class="diag-item">
          <div><strong>${escapeHtml(r.id)}</strong> → <strong>${escapeHtml(r.outcome)}</strong></div>
          <div class="diag-path">${escapeHtml(r.primary_path)}</div>
          <div>Status: ${escapeHtml(r.baseline_status)} → ${escapeHtml(r.post_status)} | Arus: ${r.baseline_current_ma}mA → ${r.post_current_ma}mA</div>
        </div>`
      )
      .join("");
    if (payload.recommended) {
      html += `<div class="diag-item"><strong>Rekomendasi:</strong> ${escapeHtml(payload.recommended)}</div>`;
    }
    out.innerHTML = html;
  }

  async function loadLogs() {
    const viewer = document.getElementById("log-viewer");
    viewer.textContent = "Memuat log...";
    const res = await ksuExec(`${CTL} log 40`);
    viewer.textContent = res.errno === 0 ? (res.stdout || "(Log masih kosong)") : (res.stderr || "Gagal memuat log");
  }

  function escapeHtml(s) {
    return String(s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  function wireEvents() {
    if (!hasKsu) {
      document.getElementById("preview-banner").classList.remove("hidden");
    }

    document.getElementById("btn-refresh").addEventListener("click", () => refreshStatus(false));

    document.getElementById("cfg-enabled").addEventListener("change", () => setMainDirty(true));
    document.getElementById("cfg-stop").addEventListener("input", () => {
      updateLimitVisuals();
      setMainDirty(true);
    });
    document.getElementById("cfg-resume").addEventListener("input", () => {
      updateLimitVisuals();
      setMainDirty(true);
    });

    document.querySelectorAll("[data-step]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const [field, deltaStr] = btn.dataset.step.split(":");
        const delta = parseInt(deltaStr, 10);
        const input = document.getElementById(field === "stop" ? "cfg-stop" : "cfg-resume");
        input.value = String(parseInt(input.value, 10) + delta);
        updateLimitVisuals();
        setMainDirty(true);
      });
    });

    document.querySelectorAll("[data-preset]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const val = parseInt(btn.dataset.preset, 10);
        document.getElementById("cfg-stop").value = String(val);
        updateLimitVisuals();
        setMainDirty(true);
      });
    });

    document.getElementById("mode-bypass").addEventListener("click", () => {
      setModeUI("bypass");
      setMainDirty(true);
    });
    document.getElementById("mode-cut").addEventListener("click", () => {
      setModeUI("cut");
      setMainDirty(true);
    });

    document.getElementById("btn-save-main").addEventListener("click", () => {
      saveMainConfig().catch((e) => showToast(e.message));
    });

    document.getElementById("btn-manual-bypass").addEventListener("click", async () => {
      const next = !(lastState?.config?.manual_bypass);
      const res = await ksuExec(`${CTL} bypass ${next ? "on" : "off"}`);
      if (res.errno === 0) {
        showToast(next ? "Bypass Gaming diaktifkan sekarang" : "Bypass Gaming dimatikan");
        await refreshStatus(false);
      } else {
        showToast(`Gagal: ${res.stderr}`);
      }
    });

    document.getElementById("btn-force-once").addEventListener("click", async () => {
      const next = !(lastState?.config?.force_charge_once);
      const res = await ksuExec(`${CTL} once ${next ? "on" : "off"}`);
      if (res.errno === 0) {
        showToast(next ? "Mode Cas 100% Sekali aktif hingga kabel dicabut" : "Mode Cas 100% Sekali dimatikan");
        await refreshStatus(false);
      } else {
        showToast(`Gagal: ${res.stderr}`);
      }
    });

    document.getElementById("cfg-temp-protect").addEventListener("change", () => { dirtyProt = true; });
    document.getElementById("cfg-max-temp").addEventListener("input", () => {
      updateTempVisuals();
      dirtyProt = true;
    });
    document.getElementById("cfg-resume-temp").addEventListener("input", () => {
      updateTempVisuals();
      dirtyProt = true;
    });
    document.getElementById("cfg-max-volt").addEventListener("input", () => { dirtyProt = true; });
    document.getElementById("btn-save-prot").addEventListener("click", () => {
      saveProtectionConfig().catch((e) => showToast(e.message));
    });

    document.getElementById("cfg-switch").addEventListener("change", () => {
      toggleCustomBox();
      dirtySwitch = true;
    });
    document.getElementById("cfg-custom-path").addEventListener("input", () => { dirtySwitch = true; });
    document.getElementById("cfg-custom-en").addEventListener("input", () => { dirtySwitch = true; });
    document.getElementById("cfg-custom-dis").addEventListener("input", () => { dirtySwitch = true; });
    document.getElementById("btn-save-switch").addEventListener("click", () => {
      saveSwitchConfig().catch((e) => showToast(e.message));
    });

    document.getElementById("btn-probe").addEventListener("click", () => {
      runProbe().catch((e) => showToast(e.message));
    });
    document.getElementById("btn-test").addEventListener("click", () => {
      runLiveTest().catch((e) => showToast(e.message));
    });

    document.getElementById("btn-daemon-start").addEventListener("click", async () => {
      const res = await ksuExec(`${CTL} daemon start`);
      showToast(res.errno === 0 ? "Daemon dijalankan" : `Gagal: ${res.stderr}`);
      await refreshStatus(false);
    });
    document.getElementById("btn-daemon-restart").addEventListener("click", async () => {
      const res = await ksuExec(`${CTL} daemon restart`);
      showToast(res.errno === 0 ? "Daemon direstart" : `Gagal: ${res.stderr}`);
      await refreshStatus(false);
    });
    document.getElementById("btn-daemon-stop").addEventListener("click", async () => {
      const res = await ksuExec(`${CTL} daemon stop`);
      showToast(res.errno === 0 ? "Daemon dihentikan & charging dipulihkan" : `Gagal: ${res.stderr}`);
      await refreshStatus(false);
    });

    document.getElementById("btn-toggle-logs").addEventListener("click", () => {
      const box = document.getElementById("log-container");
      box.classList.toggle("hidden");
      if (!box.classList.contains("hidden")) {
        loadLogs();
      }
    });
    document.getElementById("btn-refresh-logs").addEventListener("click", loadLogs);
  }

  document.addEventListener("DOMContentLoaded", () => {
    wireEvents();
    refreshStatus(true);
    setInterval(() => {
      if (!document.hidden) {
        refreshStatus(false);
      }
    }, 3000);
  });
})();
