# AutoCut untuk KernelSU

Modul ini memutus pengisian saat baterai mencapai 80% dan menyambungkannya
kembali saat turun ke 75%. Selisih ini mencegah kontrol pengisian hidup-mati
terus di sekitar satu persentase.

## Penting: konfigurasi kontrol perangkat

Modul **tidak aktif secara default**. Belum ada jalur kontrol sysfs yang
terverifikasi untuk firmware Advan X1, jadi modul sengaja tidak menebak atau
menulis ke kontrol charger yang belum dipastikan. Kernel/ROM yang berbeda juga
dapat menampilkan antarmuka yang berbeda. Tanpa jalur kontrol yang benar,
modul tidak dapat memutus pengisian.

Sebelum mengaktifkan fitur:

1. Periksa antarmuka power supply pada perangkat, misalnya dengan
   `ls -l /sys/class/power_supply/` dan membaca `uevent` setiap direktori.
2. Pastikan dokumentasi kernel/ROM atau pengujian yang aman mengonfirmasi file
   yang dapat ditulis untuk mengaktifkan/menonaktifkan pengisian. Jangan mencoba
   menulis ke node sysfs secara acak.
3. Edit `module/config.sh` dan isi `CHARGE_CONTROL_PATH` dengan jalur tersebut.
   Nilai bawaan untuk kontrol adalah `STOP_VALUE=0` dan `START_VALUE=1`.
   Jika kontrolnya adalah `input_suspend`, biasanya nilainya terbalik:
   `STOP_VALUE=1` dan `START_VALUE=0`; tetap pastikan perilakunya untuk kernel
   perangkat Anda sebelum digunakan.
4. Sesuaikan `BATTERY_CAPACITY_PATH` bila node kapasitas baterai berbeda.
5. Buat ZIP dengan **isi** folder `module/` di root ZIP, lalu pasang ZIP melalui
   aplikasi KernelSU dan reboot. Setelah mengubah konfigurasi, reboot kembali.

Contoh pengaturan ambang di `module/config.sh`:

```sh
STOP_LEVEL=80
START_LEVEL=75
POLL_INTERVAL=30
```

Nilai ambang bisa diubah sesuai kebutuhan. `START_LEVEL` harus lebih rendah
daripada `STOP_LEVEL`. Jika jalur kontrol kosong, tidak ada, atau tidak dapat
ditulis, modul mencatat pesan dan keluar tanpa mengubah status pengisian.

Matikan atau hapus modul melalui aplikasi KernelSU jika pengisian tidak bekerja
seperti yang diharapkan. Modul ini tidak menggantikan perlindungan baterai
perangkat keras dan belum diuji pada perangkat fisik Advan X1.
