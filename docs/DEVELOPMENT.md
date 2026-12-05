# Toolchain & Lingkungan Development

Semua fakta di dokumen ini diverifikasi di mesin ini pada **2026-10-02**.
Kalau angkanya berbeda dengan mesinmu, perbarui dokumen ini, jangan asal
menyesuaikan kode.

Cek cepat sebelum mulai kerja:

```bash
./scripts/check-deps.sh
```

Script bantu lain di `scripts/`:

| Script | Gunanya |
|---|---|
| `check-deps.sh` | cek toolchain, library dev, lib runtime, dan aset |
| `install-deps.sh` | pasang yang kurang lewat `pkexec rum install` (idempoten) |
| `build-test.sh` | `cargo build` + `test` + `clippy` sekaligus, keluar != 0 kalau ada yang merah |
| `try-niri.sh` | jalankan picker di sesi Niri: dry-run DMS/Noctalia lalu GUI (`--dry` untuk berhenti setelah dry-run) |
| `try-hyprland.sh` | sama untuk Hyprland: dry-run Noctalia/DMS/Caelestia/Ambxst lalu GUI |

## ⚠️ Penting: `rpm -q` buta terhadap overlay

Toolchain ini dipasang ke **overlay**, dan `rum` menyimpannya di rpmdb yang
terpisah dari base image. Dua rpmdb itu ada berdampingan:

```
$ rum paths
mode: split (RakuOS overlay)
base snapshot rpmdb: /usr/share/rpm
overlay rpmdb:       /var/lib/rakuos/rum-rpmdb
```

`rpm -q` membaca base saja, jadi paket yang ada di overlay terlihat "tidak
terpasang" padahal file-nya utuh di `/usr/bin` dan `/usr/lib64/pkgconfig`.
Ini bukan rpmdb rusak dan bukan pencatatan yang hilang; transaksinya masih
ada, di tempat lain:

```
$ rum history list
  ID  Date and time        Action(s)    Altered
   9  2026-10-02 10:10:31  Install           82
  10  2026-10-02 10:11:58  Install            2
```

Cara yang benar untuk bertanya "apakah paket ini terpasang":

```
$ rum origin rust          ->  rust: Overlay
$ rpm --dbpath /var/lib/rakuos/rum-rpmdb -q rust
rust-1.98.1-1.fc44.x86_64
```

Jangan pernah menyimpulkan "tidak terpasang" dari `rpm -q` saja.

```
rpm -q rust          -> package rust is not installed
rpm -q cargo         -> package cargo is not installed
rpm -q clippy        -> package clippy is not installed
rpm -q rustfmt       -> package rustfmt is not installed
rpm -q gtk4-devel    -> package gtk4-devel is not installed
rpm -qf /usr/bin/rustc        -> file is not owned by any package
rpm -qf /usr/lib64/pkgconfig/gtk4.pc -> file is not owned by any package
```

Jadi: file ada, catatannya ada, tapi di rpmdb yang berbeda. Yang tidak ada
adalah paket yang hilang — overhaul image tidak merusak toolchain selama
overlay masih menyimpan transaksinya.

Yang **masih** tercatat dengan benar dan aman:

```
gtk4-4.22.5-2.fc44          libgtk-4.so.1
libadwaita-1.9.4-1.fc44     libadwaita-1.so.0
librsvg2-2.62.3-1.fc44
gdk-pixbuf2-2.44.6
```

### Apa artinya secara praktis

| Situasi | Akibat |
|---|---|
| `cargo build` hari ini | **Berhasil.** Semua file lengkap ada |
| `dnf install <paket>` lagi | Menginstal ulang, menimpa file yang sama. Tidak merusak |
| `dnf update` | Tidak meng-upgrade toolchain — rpmdb tidak tahu ada toolchain |
| `dnf remove rust` | Gagal / tidak berefek, karena paket tidak dianggap terpasang |
| `bootc upgrade`, ganti image, rpmdb dibangun ulang | **Berisiko.** Kalau image baru tidak menyebut paket-paket ini, toolchain hilang total |

### Yang harus dilakukan

1. **Jangan dihapus manual** `/usr/bin/rustc`, `/usr/bin/cargo`, atau file `.pc`
   di `/usr/lib64/pkgconfig/`. Tidak ada paket yang bisa memulihkannya kalau hilang.
2. Untuk mengecek keberadaan paket, jangan pakai `rpm -q`. Pakai `rum origin <paket>`.
   Lihat `docs/SAFETY.md` untuk versi lengkapnya.
3. Kalau sebuah image baru tidak menyebut toolchain di dalamnya, toolchain itu
   hilang dari base image — tapi masih bisa dipulihkan dari overlay selama
   transaksinya belum di-reset.

## Yang terverifikasi sekarang

| Tool | Versi | Dipakai untuk |
|---|---|---|
| rustc | 1.98.1 (Fedora 1.98.1-1.fc44) | compile |
| cargo | 1.98.1 | build, test, run |
| rustfmt | 1.9.0 | `cargo fmt` |
| clippy | 0.1.98 | `cargo clippy` |
| GTK | 4.22.5 | widget & render SVG |
| libadwaita | 1.9.4 | `ApplicationWindow` |
| glib/gio | 2.88.3 | `gdk::Texture`, `gio::File` |
| cairo | 1.18.4 | render |
| pango | 1.57.1 | teks, ellipsize |
| librsvg | 2.62.3 | render logo SVG saat runtime |
| pkg-config | — | mencari `.pc` |
| rum | 0.1.0 | deteksi paket terpasang, lewat `rum origin` (fitur C2) |
| git | 2.55.0 | version control |

Minimum yang harus dipenuhi: **rustc ≥ 1.80**, **GTK ≥ 4.14** (dibutuhkan
`gdk::Texture::from_file` untuk SVG), **libadwaita ≥ 1.6** (feature `v1_6` di
`Cargo.toml`; mengubahnya berarti mengubah minimum ini juga).

## Build butuh apa

`cargo build` untuk crate ini butuh:

1. **Toolchain Rust**: `rustc`, `cargo`, `rustfmt`, `cargo-clippy`
2. **File `.pc`**: `gtk4.pc`, `libadwaita-1.pc`, `glib-2.0.pc`, `gio-2.0.pc`,
   `cairo.pc`, `pango.pc`, `gobject-2.0.pc`
3. Tidak ada build script di `Cargo.toml`, jadi tidak butuh compiler C atau
   header untuk crate ini sendiri.

Perintah standar:

```bash
cargo build                  # debug
cargo test                   # unit test, tanpa display
cargo clippy --all-targets
cargo fmt --all
cargo run                    # jalankan picker
```

## Di mana testnya

Semua test ada di **`src/tests/`**, satu folder, bukan diselipkan di bawah file
yang diuji. File produksi hanya menyimpan deklarasinya, tiga baris:

```rust
#[cfg(test)]
#[path = "tests/backup.rs"]
mod tests;
```

`#[path]` hanya memindahkan **lokasi file**. Modulnya tetap
`crate::backup::tests`, jadi `use super::*;` di dalam test masih menunjuk ke
`crate::backup` seperti biasa, dan nama test di hasil `cargo test` tidak
berubah (`backup::tests::...`).

Penamaan filenya mengikuti sumbernya: `src/backup.rs` -> `src/tests/backup.rs`.
Kalau satu file punya beberapa blok test, tambahkan suffix namanya:
`src/switch.rs` punya `src/tests/switch.rs`, `src/tests/switch_prepare.rs`,
`src/tests/switch_install.rs` dan `src/tests/switch_uninstall.rs`.

Dipisah supaya file produksi bisa dibaca tanpa melewati 400 baris test, dan
supaya tidak ada yang tergoda membuang test waktu merapikan rilis. Test tidak
pernah ikut ke binary — `#[cfg(test)]` membuatnya tidak dikompilasi sama sekali
saat `cargo build`, dan itu bisa dibuktikan:

```bash
strings target/release/rakuos-shell-picker | grep -c two_switches_in_a_row   # 0
```

Test baru = file baru di `src/tests/`, bukan blok baru di bawah file produksi.

## CI

`.github/workflows/ci.yml` jalan di setiap push ke `main` dan setiap pull
request, di container `fedora:latest` (platform RakuOS, dan `gtk4-devel` serta
`libadwaita-devel` ada di dnf). Dua job:

| Job | Perintah |
|---|---|
| `test` | `cargo build --locked`, `cargo test --locked`, `cargo clippy --all-targets --locked -- -D warnings` |
| `fmt` | `cargo fmt --all -- --check` |

Agar merah di CI berarti sama dengan merah di mesinmu, jalankan hal yang sama
sebelum push:

```bash
./scripts/build-test.sh && cargo fmt --all -- --check
```

`--locked` membuat CI gagal kalau `Cargo.lock` tidak sinkron dengan
`Cargo.toml`, jadi commit `Cargo.lock` setiap kali dependency berubah. Clippy
memakai `-D warnings`: peringatan baru dari clippy Fedora yang lebih baru
diperbaiki di kode, bukan dimatikan di workflow.

Dependabot (`.github/dependabot.yml`) membuka paling banyak tiga PR crate dan
satu PR actions per bulan.

## Test yang menyentuh config asli

Dua test ditandai `#[ignore]` karena membaca `$HOME` yang sebenarnya. Keduanya
**read-only terhadap config user** dan menulis hanya ke direktori sementara
unik per proses di `$TMPDIR` (dibersihkan di akhir):

| Test | Kembaran hermetic (jalan di CI) |
|---|---|
| `backup::the_real_noctalia_setup_backs_up_and_verifies` | `a_whole_noctalia_setup_backs_up_verifies_and_restores` |
| `switch::prepare_tests::a_real_switch_to_dms_stops_after_the_backup` | `a_packaged_shell_is_backed_up_even_though_it_is_not_installed_yet` |

Jalankan hanya kalau mau memeriksa kode terhadap desktop yang sungguh dipakai:

```bash
cargo test -- --include-ignored
```

Test baru yang membutuhkan home tidak boleh memakai `$HOME` asli. Pakai
`scratch()` / `sandbox()` di file test masing-masing.

## Runtime butuh apa

| Kebutuhan | Alasan | Tanpa ini |
|---|---|---|
| Wayland + compositor berjalan | app butuh display | gagal start |
| `rum` | mendeteksi shell terpasang | `rpm -q` hanya melihat base image, sehingga shell di overlay selalu terbaca "not installed" |
| `/proc` | mendeteksi proses berjalan | status "running" tak pernah muncul |
| `~/.config/hypr/config/windowrules.lua` berisi rule ShellPicker | window ikut di-tile tanpa rule | rasio persegi hilang |
| `~/.config/niri/config.kdl` berisi `window-rule` ShellPicker | di Niri window ikut di-tile tanpa rule | rasio persegi hilang |

Rule yang dibutuhkan:

```lua
hl.window_rule({ match = { class = "^(org\\.rakuos\\.ShellPicker)$" }, float = true, size = { "806", "806" } })
```

```kdl
window-rule {
    match app-id="^(org.rakuos.ShellPicker)$"
    open-floating true
}
```

## librsvg: tidak ada file `.pc`, dan itu normal

`librsvg-2.0.pc` tidak ada di mesin ini. **Bukan masalah.** Crate ini tidak
memakai librsvg saat build — SVG dimuat lewat GDK saat runtime, dan itu sudah
terbukti bekerja (keempat logo tampil).

Jangan tambahkan crate yang butuh librsvg di build time "supaya aman" — justru
itu yang akan menggagalkan build.

## Tool opsional

Belum terpasang di mesin ini. Berguna, tidak wajib:

| Tool | Paket Fedora | Gunanya |
|---|---|---|
| rust-analyzer | `rust-analyzer` | autocomplete, goto-def, inline diagnostic |
| gdb | `gdb` | backtrace saat crash |
| gtk4-demo | `gtk4-demo` | membandingkan widget GTK secara visual |
| python3-gobject | sudah terpasang | inspeksi widget dari script |
| ImageMagick | sudah terpasang | cek batas artwork SVG |

## Kalau harus pasang ulang

Cara rakuos, lewat script:

```bash
./scripts/install-deps.sh        # pkexec rum install, hanya yang kurang
```

Setara manualnya (rakuos):

```bash
pkexec rum install -y rustfmt clippy rust cargo gtk4-devel libadwaita-devel
```

Bukan rakuos:

```bash
sudo dnf install -y rustfmt clippy rust cargo gtk4-devel libadwaita-devel
```

Lalu pastikan tercatat benar:

```bash
for p in rust cargo clippy rustfmt gtk4-devel libadwaita-devel; do
  rpm -q "$p" || echo "GAGAL: $p tidak tercatat"
done
./scripts/check-deps.sh
```

Kalau `rpm -q` bilang tidak terpasang padahal file-nya ada, berarti rpmdb
lagi tidak konsisten — bukan berarti pemasangan gagal.

## Aturan

1. `./scripts/check-deps.sh` harus hijau sebelum mulai coding.
2. Kalau menambah dependency, catat alasannya, dan pastikan
   `cargo clippy --all-targets` tetap bersih.
3. Jangan menambah crate yang butuh library sistem baru di build time tanpa
   mengupdate bagian "Build butuh apa" di dokumen ini.
4. Kalau environment berubah (toolchain, versi GTK), perbarui tabel di atas
   beserta tanggal verifikasinya.
5. Angka di [UI.md](UI.md) dan [FEATURES.md](FEATURES.md) harus tetap sinkron
   dengan kode. Jangan menulis jumlah test di dokumen; angkanya cepat basi.
