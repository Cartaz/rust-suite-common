# rust-suite-common

Crate condivise in Rust per la suite di applicazioni desktop Linux (CachyOS / Arch + KDE Plasma Wayland) con design system **Dark Neumorphism**:

- `suite-platform`: percorsi XDG (`0700`/`0600`), scritture atomiche con `fsync` e `hard_link` collision-free, `flock`, log ring-buffer.
- `suite-dbus`: notifiche Freedesktop D-Bus via `zbus` (connessione riusata, conferma `u32`, timeout), dialoghi file XDG Portal (`rfd`), scorciatoie globali via portal, icona nel tray (`ksni`) e Secret Service compatibile con Python `keyring`.
- `suite-process`: gestione dei processi figli (thread di spawn dedicato, gruppo di processi con chiusura `SIGTERM`/`SIGKILL`, ambiente Intel oneAPI/SYCL isolato, lettura dei log).
- `suite-ui`: design system Dark Neumorphism su `iced` 0.14, con renderer `tiny-skia` (predefinito) o `wgpu` scelto tramite feature Cargo; doppie ombre gaussiane SDF cachate e `InsetSurface` a 3 livelli.
