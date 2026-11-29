//! Native KDE/Freedesktop StatusNotifierItem system tray via `ksni` + `resvg`.

pub use ksni;

use ksni::blocking::TrayMethods;
use resvg::tiny_skia;
use resvg::usvg;
use tokio::sync::mpsc::UnboundedSender;

/// Standard tray action emitted when the user interacts with the tray icon or menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimpleTrayEvent {
    ShowWindow,
    CancelOperation,
    Quit,
}

/// Configuration for a minimal desktop system tray icon.
#[derive(Debug, Clone)]
pub struct SimpleTrayConfig {
    pub id: String,
    pub title: String,
    pub tooltip: String,
    pub show_label: String,
    pub cancel_label: Option<String>,
    pub quit_label: String,
    pub icon_svg: Option<Vec<u8>>,
}

/// Rasterizes an SVG icon into network-byte-order ARGB32 pixels for `ksni::Icon`.
pub fn rasterize_svg_argb32(svg_bytes: &[u8], size: u32) -> Option<ksni::Icon> {
    let opts = usvg::Options::default();
    let tree = usvg::Tree::from_data(svg_bytes, &opts).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let tree_size = tree.size();
    let sx = size as f32 / tree_size.width().max(1.0);
    let sy = size as f32 / tree_size.height().max(1.0);
    let scale = sx.min(sy);
    let tx = (size as f32 - tree_size.width() * scale) * 0.5;
    let ty = (size as f32 - tree_size.height() * scale) * 0.5;
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // tiny-skia stores premultiplied RGBA; StatusNotifierItem expects unpremultiplied ARGB32 big-endian.
    let src = pixmap.data();
    let mut argb = Vec::with_capacity(src.len());
    for px in src.as_chunks::<4>().0 {
        let a = px[3];
        let (r, g, b) = if a == 0 {
            (0, 0, 0)
        } else if a == 255 {
            (px[0], px[1], px[2])
        } else {
            let af = a as f32 / 255.0;
            (
                ((px[0] as f32 / af).round() as u32).min(255) as u8,
                ((px[1] as f32 / af).round() as u32).min(255) as u8,
                ((px[2] as f32 / af).round() as u32).min(255) as u8,
            )
        };
        argb.push(a);
        argb.push(r);
        argb.push(g);
        argb.push(b);
    }

    Some(ksni::Icon {
        width: size as i32,
        height: size as i32,
        data: argb,
    })
}

struct SimpleTray {
    config: SimpleTrayConfig,
    icon_pixmap: Vec<ksni::Icon>,
    tx: UnboundedSender<SimpleTrayEvent>,
}

impl ksni::Tray for SimpleTray {
    fn id(&self) -> String {
        self.config.id.clone()
    }

    fn title(&self) -> String {
        self.config.title.clone()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icon_pixmap.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.config.tooltip.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(SimpleTrayEvent::ShowWindow);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let mut items: Vec<ksni::MenuItem<Self>> = Vec::new();
        items.push(
            StandardItem {
                label: self.config.show_label.clone(),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(SimpleTrayEvent::ShowWindow);
                }),
                ..Default::default()
            }
            .into(),
        );
        if let Some(cancel_label) = &self.config.cancel_label {
            items.push(
                StandardItem {
                    label: cancel_label.clone(),
                    activate: Box::new(|tray: &mut Self| {
                        let _ = tray.tx.send(SimpleTrayEvent::CancelOperation);
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.push(ksni::MenuItem::Separator);
        items.push(
            StandardItem {
                label: self.config.quit_label.clone(),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(SimpleTrayEvent::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

/// Handle to a running StatusNotifierItem tray; call `shutdown()` on app exit.
pub struct SimpleTrayHandle {
    inner: ksni::blocking::Handle<SimpleTray>,
}

impl SimpleTrayHandle {
    pub fn shutdown(&self) {
        self.inner.shutdown();
    }
}

/// Spawns a StatusNotifierItem tray on a background thread. Returns `None` if
/// no D-Bus session or StatusNotifierWatcher is available.
pub fn spawn_simple_tray(
    config: SimpleTrayConfig,
    tx: UnboundedSender<SimpleTrayEvent>,
) -> Option<SimpleTrayHandle> {
    let icon_pixmap = config
        .icon_svg
        .as_deref()
        .and_then(|svg| rasterize_svg_argb32(svg, 48))
        .into_iter()
        .collect();
    let tray = SimpleTray {
        config,
        icon_pixmap,
        tx,
    };
    match tray.spawn() {
        Ok(inner) => Some(SimpleTrayHandle { inner }),
        Err(err) => {
            tracing::debug!("System tray non disponibile: {err}");
            None
        }
    }
}
