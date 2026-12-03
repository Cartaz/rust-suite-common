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

/// Widget to wrap the whole content of a window with.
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

/// Last drawn frames. The window has two buffers, so a frame may update either.
#[derive(Default)]
struct State(RefCell<Frames>);

#[derive(Default)]
struct Frames {
    last: [Vec<Layer>; 2],
    whole_redraws: u16,
}

impl Frames {
    /// Record a frame, and tell whether to draw the window once instead of its changed areas.
    fn record(&mut self, frame: &[Layer], window: Rectangle) -> bool {
        let whole = self.last.iter().any(|last| {
            let areas = damage::diff(last, frame, |layer| vec![layer.bounds], Layer::damage);
            damage::group(areas, window).len() > MAX_AREAS
        });
        self.last.swap(0, 1);
        self.last[0].clear();
        self.last[0].extend_from_slice(frame);
        whole
    }

    /// Bounds of an empty layer. The renderer draws the bounds of changed layers again, so those
    /// of a whole redraw differ from the ones of the frames before.
    fn marker(&mut self, whole: bool, window: Rectangle) -> Rectangle {
        if !whole {
            // Outside of the window: it costs nothing.
            return Rectangle::new(Point::new(-2.0, -2.0), Size::new(1.0, 1.0));
        }
        self.whole_redraws = (self.whole_redraws + 1) % 4;
        // The renderer groups areas starting from the ones centred closest to the origin: only an
        // area centred on it takes in all the others.
        Rectangle::new(Point::ORIGIN, Size::ZERO)
            .expand([window.height, window.width])
            .expand(f32::from(1 + self.whole_redraws))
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

        let mut frames = tree.state.downcast_ref::<State>().0.borrow_mut();
        let whole = frames.record(renderer.layers(), *viewport);
        renderer.with_layer(frames.marker(whole, *viewport), |_| {});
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
        let mut frames = Frames::default();
        for _ in 0..8 {
            let before = frames.marker(false, window);
            let (first, second) = (frames.marker(true, window), frames.marker(true, window));
            assert!(before != first && first != second && second != before);
            for (previous, current) in [(before, first), (first, second), (second, before)] {
                let corners = [0.0, 700.0, 1400.0].into_iter().flat_map(|x| {
                    [0.0, 400.0, 850.0]
                        .map(|y| Rectangle::new(Point::new(x, y), Size::new(40.0, 50.0)))
                });
                let areas = corners.chain([previous, current]).collect();
                assert_eq!(damage::group(areas, window), [window]);
            }
        }
        let idle = frames.marker(false, window);
        assert_eq!(idle, frames.marker(false, window));
        assert_eq!(idle.intersection(&window), None);
    }
}
