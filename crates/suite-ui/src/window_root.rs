//! Root of a window, which draws everything once when much of it changes.
//!
//! `iced_tiny_skia` draws the whole interface again for each changed area. A new page or a scroll
//! changes hundreds of small areas, and took many times as long as drawing the window once.

use std::cell::RefCell;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, mouse};
use iced_tiny_skia::Layer;
use iced_tiny_skia::graphics::damage;

/// Changed areas which take about as long to draw as the whole window.
const MAX_AREAS: usize = 16;

/// Widget to wrap the whole content of a window with. Overlays are not counted: menus and tooltips
/// are small, and drawn after it.
pub struct WindowRoot<'a, Message> {
    content: Element<'a, Message>,
}

pub fn window_root<'a, Message>(
    content: impl Into<Element<'a, Message>>,
) -> WindowRoot<'a, Message> {
    WindowRoot {
        content: content.into(),
    }
}

/// Last drawn frame.
#[derive(Default)]
struct State(RefCell<Frame>);

#[derive(Default)]
struct Frame {
    layers: Vec<Layer>,
    whole_redraws: u32,
}

impl Frame {
    /// Replace the last frame, and tell whether too many areas changed.
    fn replace(&mut self, layers: &[Layer], window: Rectangle) -> bool {
        let areas = damage::diff(
            &self.layers,
            layers,
            |layer| vec![layer.bounds],
            Layer::damage,
        );
        self.layers.clear();
        self.layers.extend_from_slice(layers);
        damage::group(areas, window).len() > MAX_AREAS
    }

    /// Bounds of an empty layer. When they change, the renderer draws the window once. A window has
    /// more than one buffer, and they change for each buffer still showing an older frame.
    fn marker(&self, window: Rectangle) -> Rectangle {
        // The renderer groups areas starting from the ones centred closest to the origin: only an
        // area centred on it takes in all the others.
        Rectangle::new(Point::ORIGIN, Size::ZERO)
            .expand([window.height, window.width])
            .expand((1 + self.whole_redraws % 4) as f32)
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for WindowRoot<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;

        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );

        let mut last = tree.state.downcast_ref::<State>().0.borrow_mut();
        if last.replace(renderer.layers(), *viewport) {
            last.whole_redraws = last.whole_redraws.wrapping_add(1);
        }
        renderer.with_layer(last.marker(*viewport), |_| {});
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<WindowRoot<'a, Message>> for Element<'a, Message> {
    fn from(root: WindowRoot<'a, Message>) -> Self {
        Self::new(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_redraw_takes_in_every_changed_area() {
        let window = Rectangle::with_size(Size::new(1440.0, 900.0));
        let mut frame = Frame::default();
        for _ in 0..8 {
            let before = frame.marker(window);
            frame.whole_redraws += 1;
            let after = frame.marker(window);
            assert_ne!(before, after);
            let corners = [0.0, 700.0, 1400.0].into_iter().flat_map(|x| {
                [0.0, 400.0, 850.0].map(|y| Rectangle::new(Point::new(x, y), Size::new(40.0, 50.0)))
            });
            let areas = corners.chain([before, after]).collect();
            assert_eq!(damage::group(areas, window), [window]);
        }
    }
}
