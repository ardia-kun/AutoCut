# AutoCut Charger — Modul KernelSU untuk Advan X1

![Target Device](https://img.shields.io/badge/Device-Advan%20X1%20(MT6789)-0ea5e9?style=flat-square)
![Root Platform](https://img.shields.io/badge/Root-KernelSU%20%2F%20APatch-22c55e?style=flat-square)
![Written in Rust](https://img.shields.io/badge/Language-Rust%20(Static%20ARM64)-f97316?style=flat-square)
![License](https://img.shields.io/badge/License-MIT-64748b?style=flat-square)

Modul **KernelSU** berbasis **Rust** (*zero-dependency*, binary ELF statis `aarch64-unknown-linux-musl`) yang dirancang khusus untuk mengontrol **batas pemotongan charger (AutoCut)** dan **Bypass Charging** pada **Advan X1** (MediaTek Helio G100 / `mt6789`, Android 14).

---

## Daftar Isi

- [Fitur Utama & Prioritas Proteksi](#fitur-utama--prioritas-proteksi)
- [Arsitektur Sistem](#arsitektur-sistem)
- [Spesifikasi Target & Hirarki Switch MT6789](#spesifikasi-target--hirarki-switch-mt6789)
- [Panduan Instalasi & Uninstall](#panduan-instalasi--uninstall)
- [Cara Mengontrol Batas Pemotongan Charger](#cara-mengontrol-batas-pemotongan-charger)
  - [1. KernelSU WebUI (Antarmuka Visual)](#1-kernelsu-webui-antarmuka-visual)
  - [2. CLI Native (`autocut` / `autocutctl`)](#2-cli-native-autocut--autocutctl)
  - [3. Tombol Action KernelSU (`action.sh`)](#3-tombol-action-kernelsu-actionsh)
- [Referensi Parameter `config.conf`](#referensi-parameter-configconf)
- [Struktur Repositori](#struktur-repositori)
- [Cara Build & Uji dari Source](#cara-build--uji-dari-source)
- [Troubleshooting & FAQ](#troubleshooting--faq)
- [Disclaimer & Lisensi](#disclaimer--lisensi)

---

## Fitur Utama & Prioritas Proteksi

- **Daemon Event-Driven (`autocutd`)**:
  - Mendengarkan event kernel `power_supply` secara langsung via `NETLINK_KOBJECT_UEVENT` serta mendeteksi perubahan konfigurasi instan via `inotify` + `SIGUSR1` tanpa perlu restart daemon.
  - Hemat daya: otomatis melonggarkan interval fallback saat charger tidak terpasang (`60` detik) dan aktif cepat saat tercolok (`15` detik atau sesuai konfigurasi).
- **Kontrol Batas & Histeresis (`stop_level` & `resume_level`)**:
  - Memotong atau mem-bypass pengisian tepat saat baterai mencapai `stop_level` (default `80%`) dan baru mulai mengisi ulang jika turun hingga `resume_level` (default `75%`), mencegah *micro-cycling* di satu persentase.
- **Mode Bypass / Idle (Gaming) vs Full Cut**:
  - **`bypass`** *(default)*: Menyuplai daya langsung dari charger ke sistem tanpa mengisi baterai (`current_cmd = 0 1` + `en_power_path = 1` atau `bypass_charger = 1`), menjaga suhu tetap dingin saat bermain game.
  - **`cut`**: Memutus jalur pengisian sepenuhnya hingga baterai turun ke `resume_level`.
- **Urutan Prioritas Proteksi 4 Tingkat**:
  1. **Thermal Guard (`ThermalLimit`)**: Jika `temp_protect=true` dan suhu $\ge$ `max_temp_c` (`43.0°C`), charger diputus darurat (bahkan saat mode `force_charge_once` aktif) hingga dingin $\le$ `resume_temp_c` (`39.0°C`).
  2. **Manual Bypass (`ManualBypass`)**: Mode *Bypass Gaming Sekarang* langsung menahan daya di persentase saat ini hingga kabel dicabut.
  3. **Voltage Ceiling (`VoltageLimit`)**: Memutus charger bila tegangan sel baterai $\ge$ `max_voltage_mv` (jika diaktifkan, rentang `3800–4450` mV).
  4. **Capacity Hysteresis (`CapacityLimit`)**: Memutus charger di `stop_level` dan mengisi ulang di `resume_level`.
- **MTK Re-Assert Guard & Failsafe Pemulihan**:
  - Bila driver `mtk_charger` mencoba mengaktifkan pengisian kembali di latar belakang, `autocutd` otomatis menegaskan ulang status cut dan mencatat jumlahnya pada `enforce_count`.
  - Ketika kabel dicabut (`unplug`), mode sementara (`force_charge_once` & `manual_bypass`) otomatis di-reset.
  - Ketika `autocutd` dihentikan (`SIGTERM`), modul dinonaktifkan, atau di-uninstall, pengisian daya **selalu dipulihkan** agar PMIC tidak terkunci.

---

## Arsitektur Sistem

```mermaid
flowchart LR
    UI["Kontroler: WebUI / CLI (autocutctl) / Action (action.sh)"] -->|"Tulis atomik"| CFG["/data/adb/autocut/config.conf"]
    UI -->|"Kirim SIGUSR1"| D["autocutd (Rust Daemon)"]
    CFG -->|"inotify watch"| D
    D -->|"Tulis atomik"| ST["/data/adb/autocut/status.json"]
    D -->|"Baca telemetri & tulis switch"| K["Kernel Linux MT6789 (mtk_charger / power_supply / procfs)"]
    K -->|"NETLINK_KOBJECT_UEVENT"| D
```

---

## Spesifikasi Target & Hirarki Switch MT6789

| Komponen | Spesifikasi |
|---|---|
| Perangkat Target | **Advan X1** (`ADVAN 6781` / `ADVAN_X1`) |
| Chipset / SoC | **MediaTek Helio G100** (`mt6789`, `arm64-v8a`) |
| OS Referensi | Android 14 (Stock Dido OS / Custom ROM / GSI) |
| Baterai | 5000 mAh Li-Po • 18W Fast Charging |
| Binary | Multi-call ELF `aarch64-unknown-linux-musl` (`autocut`, `autocutd`, `autocutctl`) |
| Direktori Runtime | `/data/adb/autocut/` (`config.conf`, `status.json`, `autocut.log`, `autocutd.pid`) |

### Hirarki Switch Kernel (`switch=auto`)

Pada mode `auto`, modul memindai node berikut berurutan dari prioritas tertinggi yang tersedia dan dapat ditulis:

| Prioritas | ID Switch | Path Node Kernel | Dukungan Bypass |
|---:|---|---|---|
| 1 | `mtk_bypass_charger` | `/sys/devices/platform/charger/bypass_charger` | Ya (`0` / `1`) |
| 2 | `mtk_current_cmd` | `/proc/mtk_battery_cmd/current_cmd` + `en_power_path` | Ya (lihat urutan di bawah) |
| 3 | `battery_input_suspend` | `/sys/class/power_supply/battery/input_suspend` | Tidak (Full Cut) |
| 4 | `battery_charging_enabled` | `/sys/class/power_supply/battery/charging_enabled` | Ya (`1` / `0`) |
| 5 | `battery_mmi_charging_enable` | `/sys/class/power_supply/battery/mmi_charging_enable` | Ya (`1` / `0`) |
| 6 | `mtk_master_charge_control` | `/sys/class/power_supply/mtk-master-charger/charge_control_limit` | Tidak (Full Cut) |
| 7 | `mtk_disable_charger` | `/sys/devices/platform/mt-battery/disable_charger` | Ya (`0` / `1`) |
| 8 | `battery_charge_disable` | `/sys/class/power_supply/battery/charge_disable` | Ya (`0` / `1`) |
| 9 | `mtk_charger_enable` | `/sys/devices/platform/battery/ChargerEnable` | Ya (`1` / `0`) |
| 10 | `battery_charger_enable` | `/sys/class/power_supply/battery/ChargerEnable` | Ya (`1` / `0`) |
| 11 | `battery_slate_mode` | `/sys/class/power_supply/battery/batt_slate_mode` | Tidak (Full Cut) |
| 12 | `mtk_current_limit_zero` | `constant_charge_current_max` (MTK/battery fallback `0`) | Ya (limit arus ke `0`) |
| 13 | `custom` | Path manual `/sys/...` atau `/proc/...` via `custom_switch_path` | Sesuai node |

> **Urutan Tulis Aman pada `mtk_current_cmd`:**
> - **Mode Bypass**: tulis `0 1` ke `current_cmd`, lalu pastikan `en_power_path` bernilai `1` (jalur daya sistem tetap menyala).
> - **Mode Full Cut**: tulis `0 1` ke `current_cmd`, lalu tulis `0` ke `en_power_path`.
> - **Pulihkan Charging**: aktifkan `en_power_path = 1` **terlebih dahulu**, baru tulis `0 0` ke `current_cmd`.

---

## Panduan Instalasi & Uninstall

### Instalasi
1. Unduh atau build paket flashable ZIP: `AutoCut-AdvanX1-v1.0.0.zip`.
2. Buka **KernelSU Manager** → tab **Modul** → **Pasang dari penyimpanan** (*Install from storage*).
3. Pilih file ZIP tersebut. `customize.sh` akan:
   - Memastikan perangkat berarsitektur `arm64` dan membaca identitas Advan X1 / `mt6789`.
   - Memasang shortcut CLI di `/data/adb/ksu/bin/autocut` (tetap berfungsi meski tanpa metamodule `overlayfs`).
   - Membuat konfigurasi default `/data/adb/autocut/config.conf` (atau mempertahankan konfigurasi lama saat upgrade).
   - Menjalankan `autocut probe` langsung pada log instalasi.
4. **Reboot** perangkat agar `service.sh` menjalankan daemon `autocutd` setelah `sys.boot_completed=1`.

### Uninstall
1. Hapus modul melalui **KernelSU Manager** → **Hapus** (*Remove*), lalu **Reboot**.
2. Skrip `uninstall.sh` otomatis menghentikan daemon `autocutd`, memulihkan node charging ke aktif normal, menghapus symlink CLI di `/data/adb/ksu/bin/autocut`, dan membersihkan `/data/adb/autocut`.

---

## Cara Mengontrol Batas Pemotongan Charger

### 1. KernelSU WebUI (Antarmuka Visual)
1. Buka **KernelSU Manager** → tab **Modul**.
2. Ketuk ikon **WebUI / Open** pada kartu **AutoCut Charger (Advan X1)**.
3. Fitur yang tersedia di WebUI (`module/webroot/`):
   - **Gauge Baterai Live**: Persentase real-time dengan penanda titik *Resume* & *Stop*, status badge, suhu (`°C`), tegangan (`V`), arus (`mA`), daya (`W`), tipe charger, VBUS, dan jumlah *Re-assert MTK*.
   - **Batas Pemotongan Charger**: Switch utama, slider **Stop Limit** (`20%–99%`) + tombol preset cepat (`70%`, `80%`, `85%`, `90%`, `95%`), slider **Resume Limit** (`10%–98%`), bar visual histeresis, pemilih mode **Bypass / Full Cut**, serta tombol **Simpan & Terapkan**.
   - **Aksi Cepat**: Toggle **Bypass Sekarang (Mode Gaming)** dan **Cas Penuh 100% Sekali**.
   - **Proteksi Suhu & Tegangan**: Slider batas suhu cut (`max_temp_c`), suhu lanjut (`resume_temp_c`), dan input batas tegangan maksimal (`max_voltage_mv`).
   - **Kernel Switch & Diagnostik**: Pemilih switch (`auto` / daftar switch / `custom`), tombol **Scan Node Kernel** (`probe`), dan **Uji Switch Live** (`test`).
   - **Layanan & Log**: Kontrol **Start / Restart / Stop** daemon serta penampil 40 baris log terakhir (`autocut.log`).

### 2. CLI Native (`autocut` / `autocutctl`)
Jalankan dari ADB Shell atau Termux sebagai root (`su`):

```sh
# Tampilkan status lengkap baterai, switch, dan daemon
su -c autocut status

# Set batas pemotongan charger di 80% dan mulai cas ulang di 75%
su -c autocut set 80 75

# Set batas pemotongan di 85% (resume otomatis diset ke 80% jika sebelumnya >= 85%)
su -c autocut set 85

# Ubah mode pemotongan (bypass = gaming passthrough, cut = putus total)
su -c autocut mode bypass
su -c autocut mode cut

# Aktifkan Bypass Gaming saat ini juga (di level baterai berapa pun)
su -c autocut bypass on

# Izinkan cas sampai 100% sekali hingga kabel dicabut
su -c autocut once on

# Aktifkan / nonaktifkan AutoCut secara menyeluruh
su -c autocut enable
su -c autocut disable
```

Contoh output `autocut status`:

```text
=== AutoCut Charger v1.0.0 (Advan X1) ===
Daemon      : RUNNING (pid 4210)
Device      : ADVAN X1 (mt6789)
Enabled     : true | Mode: bypass
Limits      : Stop 80% | Resume 75%
Thermal     : true (cut >= 43.0C, resume <= 39.0C)
Voltage Cap : Off
Flags       : manual_bypass=false | force_charge_once=false
Switch      : auto (resolved: mtk_current_cmd, bypass_cap: true)
Cut State   : PASSING (reason: none, re-asserts: 0)
--- Battery Telemetry (battery) ---
Capacity    : 72% | Status: Charging | Health: Good
Temp/Volt   : 36.5 C | 4150 mV (4.15 V)
Current/Pwr : 2400 mA | 9.96 W
Charger     : Connected (plugged=true, online=true, type=USB_DCP, vbus=5050 mV)
```

#### Daftar Lengkap Perintah CLI

| Perintah | Deskripsi |
|---|---|
| `autocut status [--json]` | Menampilkan telemetri baterai & status `autocutd` (format JSON jika `--json`) |
| `autocut set <STOP> [RESUME]` | Mengatur `stop_level` (`20–99`) dan opsional `resume_level` (`10–98`) |
| `autocut config [--json] [k=v ...]` | Menampilkan seluruh `config.conf` atau mengubah beberapa kunci sekaligus secara atomik |
| `autocut enable \| disable` | Mengaktifkan atau menonaktifkan modul (saat `disable` tanpa daemon, switch tetap dipulihkan) |
| `autocut mode <bypass\|cut>` | Mengatur mode pemotongan (`bypass` atau `cut`) |
| `autocut once [on\|off]` | Toggle/set `force_charge_once` (cas penuh 100% sekali hingga unplug) |
| `autocut bypass [on\|off]` | Toggle/set `manual_bypass` (bypass langsung di persentase saat ini) |
| `autocut probe [--json]` | Memindai seluruh kandidat node switch kernel dan menandai pilihan `auto` |
| `autocut test [--apply] [--json]` | Menguji switch secara live saat charger tercolok (`--apply` menyimpan switch terbaik) |
| `autocut daemon <run\|start\|stop\|restart\|status>` | Mengelola proses background daemon `autocutd` |
| `autocut log [N]` | Menampilkan `N` baris terakhir `/data/adb/autocut/autocut.log` (default `50`) |
| `autocut reset` | Mereset `config.conf` ke nilai default Advan X1 |
| `autocut dump-sysfs` | Dump lengkap `/sys/class/power_supply/*`, `/proc/mtk_battery_cmd`, dan node charger MTK |
| `autocut version \| help` | Menampilkan versi modul atau bantuan perintah |

### 3. Tombol Action KernelSU (`action.sh`)
Ketuk tombol **Action** (ikon ▶) pada modul **AutoCut Charger (Advan X1)** di KernelSU Manager:
- Menampilkan ringkasan status baterai & AutoCut secara instan.
- Menyediakan jendela **6 detik** untuk kontrol cepat menggunakan tombol fisik:
  - **Volume + (`KEY_VOLUMEUP`)**: Memutar preset batas berhenti secara berurutan (`75% → 80% → 85% → 90% → 95% → 75%`).
  - **Volume − (`KEY_VOLUMEDOWN`)**: Mengaktifkan / menonaktifkan AutoCut (`enable` / `disable`).

---

## Referensi Parameter `config.conf`

File konfigurasi berada di `/data/adb/autocut/config.conf` dan ditulis secara atomik (`config.conf.tmp` → `fsync` → `rename`):

| Parameter | Default | Rentang / Nilai Valid | Keterangan |
|---|---|---|---|
| `enabled` | `true` | `true` \| `false` | Saklar utama pengontrol AutoCut |
| `stop_level` | `80` | `20`–`99` | Persentase target untuk memutus/mem-bypass charger |
| `resume_level` | `75` | `10`–`98` (`< stop_level`) | Persentase untuk mulai mengisi ulang setelah terpotong |
| `cut_mode` | `bypass` | `bypass` \| `cut` | `bypass` menjaga pasokan daya sistem; `cut` memutus total |
| `temp_protect` | `true` | `true` \| `false` | Mengaktifkan perlindungan overheat baterai |
| `max_temp_c` | `43.0` | `30.0`–`55.0` | Batas suhu atas pemotongan darurat (°C) |
| `resume_temp_c` | `39.0` | `25.0`–`50.0` (`< max_temp_c`) | Suhu aman untuk melanjutkan pengisian (°C) |
| `max_voltage_mv` | `0` | `0` atau `3800`–`4450` | Batas tegangan maksimal sel baterai dalam mV (`0` = nonaktif) |
| `switch` | `auto` | `auto`, ID switch, atau `custom` | Pemilihan backend node switch kernel |
| `custom_switch_path` | `""` | Path diawali `/sys/` atau `/proc/` | Lokasi node manual saat `switch=custom` (tanpa `..`) |
| `custom_enable_val` | `1` | String non-kosong | Nilai yang ditulis untuk mengaktifkan pengisian pada node custom |
| `custom_disable_val` | `0` | String non-kosong | Nilai yang ditulis untuk memutus pengisian pada node custom |
| `force_charge_once` | `false` | `true` \| `false` | Abaikan batas kapasitas sekali hingga kabel dicabut |
| `manual_bypass` | `false` | `true` \| `false` | Tahan pengisian di level saat ini hingga kabel dicabut |
| `poll_interval_sec` | `15` | `2`–`120` | Interval polling fallback saat tercolok / cut aktif (detik) |
| `log_level` | `info` | `error` \| `warn` \| `info` \| `debug` | Tingkat verbositas log di `autocut.log` (rotasi otomatis 256 KB) |

---

## Struktur Repositori

```text
AutoCut/
├── .cargo/config.toml            # Konfigurasi linker statis aarch64-unknown-linux-musl (rust-lld)
├── .github/workflows/build.yml   # GitHub Actions CI: test, cross-compile & upload ZIP
├── Cargo.toml                    # Manifest Rust (zero external dependencies)
├── scripts/build.sh              # Skrip test, cross-compile, verifikasi ELF & packaging ZIP
├── src/
│   ├── lib.rs                    # EnvPaths, helper JSON & properti perangkat Android
│   ├── main.rs                   # Entrypoint multi-call (autocutd / autocutctl / autocut)
│   ├── sys.rs                    # Wrapper Linux syscall (netlink uevent, inotify, signal pipe, flock)
│   ├── logging.rs                # Rotating logger (256 KB) & formatter UTC
│   ├── config.rs                 # Parser, validator & penyimpanan atomik config.conf
│   ├── battery.rs                # Pembaca telemetri power_supply & VBUS MT6789
│   ├── switches.rs               # Registri 13 switch MTK/generic, probe & live tester
│   ├── daemon.rs                 # State machine histeresis, re-assert MTK & loop autocutd
│   └── cli.rs                    # Implementasi seluruh subperintah CLI autocutctl
├── tests/
│   └── integration_tests.rs      # Suite uji integrasi dengan simulasi sysfs/procfs MT6789
└── module/                       # Aset modul KernelSU siap kemas ke ZIP
    ├── META-INF/com/google/android/
    │   ├── update-binary
    │   └── updater-script
    ├── module.prop
    ├── customize.sh
    ├── service.sh
    ├── action.sh
    ├── uninstall.sh
    ├── sepolicy.rule
    ├── system/bin/autocut
    └── webroot/
        ├── index.html
        ├── style.css
        └── app.js
```

---

## Cara Build & Uji dari Source

### Prasyarat
- Rust toolchain dengan target ARM64 musl:
  ```bash
  rustup target add aarch64-unknown-linux-musl
  ```
- Utilitas sistem: `zip`, `binutils` (`readelf`), dan opsional `qemu-user-static` untuk menguji binary ARM64 di host `x86_64`.

### Menjalankan Pengujian & Build ZIP
```bash
git clone https://github.com/ardia-kun/AutoCut.git
cd AutoCut

# Jalankan unit & integration tests di host
cargo test

# Build penuh: test + cross-compile ARM64 statis + verifikasi ELF + kemas ZIP
bash scripts/build.sh
```

Output paket KernelSU siap flash akan tersimpan di `dist/AutoCut-AdvanX1-v1.0.0.zip`.

---

## Troubleshooting & FAQ

1. **Baterai tetap mengisi melewati batas `stop_level`**:
   - Colokkan charger terlebih dahulu, lalu jalankan:
     ```sh
     su -c autocut probe
     su -c autocut test --apply
     ```
   - Perintah `test --apply` akan menguji setiap node yang ada secara live (selalu memulihkan charging setelah tes) dan menyimpan switch paling efektif ke `config.conf`.
2. **Mode `bypass` justru tetap menurunkan persentase baterai sedikit demi sedikit**:
   - Pada sebagian varian kernel MTK, node `bypass` hanya menghentikan pengisian baterai sementara sistem menyedot daya kecil dari baterai. Jika tidak mendukung passthrough murni, Anda dapat mengecek node lain lewat `autocut test` atau beralih ke `su -c autocut mode cut`.
3. **Mengecek seluruh node power_supply & MTK yang tersedia di ROM saat ini**:
   ```sh
   su -c autocut dump-sysfs > /sdcard/autocut_sysfs.txt
   ```
   Jika menemukan node khusus di ROM custom/GSI Anda, atur dengan:
   ```sh
   su -c autocut config switch=custom custom_switch_path=/sys/... custom_enable_val=1 custom_disable_val=0
   ```
4. **Menonaktifkan modul dalam keadaan darurat**:
   - Gunakan tombol **Action** di KernelSU Manager lalu tekan **Volume −**, atau jalankan `su -c autocut disable`, atau nonaktifkan modul dari daftar modul KernelSU Manager.

---

## Disclaimer & Lisensi

> **Peringatan:** Penggunaan kontrol pengisian daya tingkat kernel memodifikasi perilaku PMIC perangkat Anda. Meskipun modul ini dilengkapi *failsafe* pemulihan otomatis saat daemon berhenti, kabel dicabut, atau modul dihapus, seluruh risiko penggunaan ditanggung oleh pengguna.

Dirilis di bawah lisensi **MIT**.