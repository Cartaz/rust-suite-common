//! Root of a window, which draws everything once when much of it changes and keeps the keys of a
//! focused text input from the shortcuts of the app.
//!
//! `iced_tiny_skia` draws the whole interface again for each changed area. A new page or a scroll
//! changes hundreds of small areas, and took many times as long as drawing the window once.

#[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
use std::cell::RefCell;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::operation::{Focusable, TextInput};
use iced::advanced::widget::{self, Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::keyboard::{self, Key, key::Named};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse};
#[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
use iced::Point;
#[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
use iced_tiny_skia::Layer;
#[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
use iced_tiny_skia::graphics::damage;

/// Changed areas which take about as long to draw as the whole window.
#[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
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

/// Last drawn frame (only needed for CPU `iced_tiny_skia` damage coalescing).
#[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
#[derive(Default)]
struct State(RefCell<Frame>);

#[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
#[derive(Default)]
struct Frame {
    layers: Vec<Layer>,
    whole_redraws: u32,
}

#[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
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

/// Operation which tells whether a text input is focused. Text editors are not counted.
#[derive(Default)]
struct Typing {
    in_text_input: bool,
    found: bool,
}

impl Operation for Typing {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    // A text input calls this and then `focusable`.
    fn text_input(&mut self, _: Option<&widget::Id>, _: Rectangle, _: &mut dyn TextInput) {
        self.in_text_input = true;
    }

    fn focusable(&mut self, _: Option<&widget::Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.found |= std::mem::take(&mut self.in_text_input) && state.is_focused();
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for WindowRoot<'_, Message> {
    fn tag(&self) -> tree::Tag {
        #[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
        {
            tree::Tag::of::<State>()
        }
        #[cfg(not(all(feature = "tiny-skia", not(feature = "wgpu"))))]
        {
            tree::Tag::stateless()
        }
    }

    fn state(&self) -> tree::State {
        #[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
        {
            tree::State::new(State::default())
        }
        #[cfg(not(all(feature = "tiny-skia", not(feature = "wgpu"))))]
        {
            tree::State::None
        }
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

        // Since iced 0.14 a text input lets go of the keys it does not use, and they would start
        // the shortcuts of the app, such as a reload, while the user types.
        if let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event
            && !matches!(
                key,
                Key::Named(Named::Tab | Named::ArrowUp | Named::ArrowDown)
            )
            && !shell.is_event_captured()
        {
            let mut typing = Typing::default();
            self.operate(tree, layout, renderer, &mut typing);
            if typing.found {
                shell.capture_event();
            }
        }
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );

        #[cfg(all(feature = "tiny-skia", not(feature = "wgpu")))]
        {
            use iced::advanced::Renderer as _;

            let mut last = tree.state.downcast_ref::<State>().0.borrow_mut();
            if last.replace(renderer.layers(), *viewport) {
                last.whole_redraws = last.whole_redraws.wrapping_add(1);
            }
            renderer.with_layer(last.marker(*viewport), |_| {});
        }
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

#[cfg(all(test, feature = "tiny-skia", not(feature = "wgpu")))]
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

    fn press(key: Key, modifiers: keyboard::Modifiers) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    }

    #[test]
    fn a_focused_text_input_keeps_the_keys_it_does_not_use() {
        use iced::advanced::clipboard;
        use iced::widget::{column, text_editor, text_input};

        let editor = text_editor::Content::<iced::Renderer>::new();
        let mut root = window_root(column![
            text_input("", "").on_input(|_| ()).width(200),
            text_editor(&editor).on_action(|_| ()).height(100),
        ]);
        let renderer = iced::Renderer::new(iced::Font::DEFAULT, iced::Pixels(16.0));
        let mut tree = Tree::new(&root as &dyn Widget<_, _, _>);
        let window = Rectangle::with_size(Size::new(400.0, 300.0));
        let node = root.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, window.size()),
        );
        let mut captured = |event: &Event, at: Point| {
            let mut messages = Vec::new();
            let mut shell = Shell::new(&mut messages);
            root.update(
                &mut tree,
                event,
                Layout::new(&node),
                mouse::Cursor::Available(at),
                &renderer,
                &mut clipboard::Null,
                &mut shell,
                &window,
            );
            shell.is_event_captured()
        };
        let click = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let reload = press(Key::Named(Named::F5), keyboard::Modifiers::empty());
        let quit = press(Key::Character("q".into()), keyboard::Modifiers::CTRL);
        let tab = press(Key::Named(Named::Tab), keyboard::Modifiers::empty());
        let input = Point::new(10.0, 10.0);
        let editor = Point::new(10.0, 80.0);

        assert!(!captured(&reload, input));

        captured(&click, input);
        assert!(captured(&reload, input));
        assert!(captured(&quit, input));
        assert!(!captured(&tab, input));

        captured(&click, editor);
        assert!(!captured(&reload, editor));
        assert!(!captured(&quit, editor));
    }
}
