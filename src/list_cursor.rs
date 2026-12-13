//! Cursor motion shared by the agent tree's list sections and the board's
//! inbox.

/// Up/down/top/bottom/half-page motion over a list whose rows run
/// `0..=last()`. Implementors supply the cursor, the last row and the
/// viewport height; the motions are written once here.
/// How far `Ctrl-D`/`Ctrl-U` move in a pane showing `viewport_rows` rows: half
/// of them, floored at one. A pane too short to show two rows would otherwise
/// halve to zero and turn both motions into no-ops, which reads as a broken key
/// rather than a small pane. One rule for the tree, its agents section and the
/// diff pane.
pub(crate) fn half_page(viewport_rows: usize) -> usize {
    (viewport_rows / 2).max(1)
}

/// The first row a pane showing `visible` rows draws, moved from `offset`
/// only as far as it takes to keep `cursor` in view.
pub(crate) fn follow(cursor: usize, offset: usize, visible: usize) -> usize {
    if cursor < offset {
        cursor
    } else if visible > 0 && cursor >= offset + visible {
        cursor + 1 - visible
    } else {
        offset
    }
}

pub trait ListCursor {
    fn cursor_mut(&mut self) -> &mut usize;

    /// The last row's index.
    fn last(&self) -> usize;

    /// Rows the pane shows, which sets the half-page step.
    fn viewport_rows(&self) -> usize;

    fn up(&mut self) {
        let cursor = self.cursor_mut();
        *cursor = cursor.saturating_sub(1);
    }

    fn down(&mut self) {
        let last = self.last();
        let cursor = self.cursor_mut();
        *cursor = (*cursor + 1).min(last);
    }

    fn top(&mut self) {
        *self.cursor_mut() = 0;
    }

    fn bottom(&mut self) {
        *self.cursor_mut() = self.last();
    }

    fn half_page_down(&mut self) {
        let (last, step) = (self.last(), half_page(self.viewport_rows()));
        let cursor = self.cursor_mut();
        *cursor = (*cursor + step).min(last);
    }

    fn half_page_up(&mut self) {
        let step = half_page(self.viewport_rows());
        let cursor = self.cursor_mut();
        *cursor = cursor.saturating_sub(step);
    }
}

#[cfg(test)]
mod tests {
    use super::{follow, ListCursor};

    #[test]
    fn the_offset_moves_only_to_keep_the_cursor_in_view() {
        assert_eq!(follow(2, 5, 4), 2, "above the view");
        assert_eq!(follow(9, 5, 4), 6, "below the view");
        assert_eq!(follow(7, 5, 4), 5, "inside the view");
        assert_eq!(follow(9, 5, 0), 5, "a pane with no rows");
    }

    struct List {
        cursor: usize,
        last: usize,
        viewport_rows: usize,
    }

    impl ListCursor for List {
        fn cursor_mut(&mut self) -> &mut usize {
            &mut self.cursor
        }
        fn last(&self) -> usize {
            self.last
        }
        fn viewport_rows(&self) -> usize {
            self.viewport_rows
        }
    }

    fn list(cursor: usize) -> List {
        List {
            cursor,
            last: 9,
            viewport_rows: 6,
        }
    }

    #[test]
    fn up_and_down_stop_at_the_ends() {
        let mut l = list(0);
        l.up();
        assert_eq!(l.cursor, 0);
        l.down();
        assert_eq!(l.cursor, 1);
        let mut l = list(9);
        l.down();
        assert_eq!(l.cursor, 9);
    }

    #[test]
    fn top_and_bottom_jump_to_the_ends() {
        let mut l = list(4);
        l.bottom();
        assert_eq!(l.cursor, 9);
        l.top();
        assert_eq!(l.cursor, 0);
    }

    #[test]
    fn half_page_moves_half_the_viewport_and_clamps() {
        let mut l = list(4);
        l.half_page_down();
        assert_eq!(l.cursor, 7);
        l.half_page_down();
        assert_eq!(l.cursor, 9);
        l.half_page_up();
        assert_eq!(l.cursor, 6);
        let mut l = list(1);
        l.half_page_up();
        assert_eq!(l.cursor, 0);
    }
}
