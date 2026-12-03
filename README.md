# rust-suite-common

Crate condivise in Rust per la suite di applicazioni desktop Linux (CachyOS / Arch + KDE Plasma Wayland) con design system **Dark Neumorphism**:

- `suite-platform`: percorsi XDG (`0700`/`0600`), scritture atomiche con `fsync` e `hard_link` collision-free, `flock`, log ring-buffer.
- `suite-dbus`: notifiche Freedesktop D-Bus via `zbus` (connessione riusata, conferma `u32`, timeout) e dialoghi file XDG Portal (`rfd`).
- `suite-ui`: design system Dark Neumorphism su `iced` 0.14 (`tiny-skia`) con doppie ombre gaussiane SDF cachate e disegnate a piccoli pezzi attorno al riquadro, e `InsetSurface` a 3 livelli.
