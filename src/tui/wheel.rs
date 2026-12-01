//! The wheel, in the browser and in StackED, which send it with the cell
//! under the mouse and the lines it turned (`App::wheel`); a terminal sends
//! none. While the mouse is in use, from a movement of it or a click until
//! the next key, the wheel scrolls the pane or the box drawn under the
//! mouse; else the pane the cursor is in. Its view moves by the lines
//! turned, and stops at its first and its last lines, as the arrows stop
//! it. The cursor in it stays on its line of the screen, the lines moving
//! under it: what the view brings there is picked, as a click there picks
//! it (`App::kept_row`); a pane's header, over its lines, is not one the
//! cursor stays on. Where the lines move no further, the cursor goes on,
//! as ↑↓ take it, while the mouse is not in use. PgUp and PgDn scroll a
//! page so too. Where the cursor follows the mouse, it then goes on the
//! line under the mouse, as the mouse over that line puts it; a side pane
//! or a list, where the mouse only marks the line under it
//! (`Spot::marked`), marks the line then under the mouse. A place with no
//! cursor in it, a text on a screen of its own or the pane beside the one
//! the cursor is in, scrolls alone, and stays where the wheel left it
//! until the next key, which brings what it picked back into sight.

use super::*;

/// How far the wheel turned: in lines, or in pages, as StackED's wheel
/// turns in pages too; down, or up below 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turned {
    Lines(i32),
    Pages(i32),
}

impl Turned {
    /// This turn then `next`, as one turn, if they are one: in the same
    /// unit, the same way. A burst of the wheel is so done once, the screen
    /// drawn once for it; turns the other way are not, as the view stops at
    /// either end, and down then up there is not the difference of the two.
    pub fn then(self, next: Turned) -> Option<Turned> {
        let same = |a: i32, b: i32| a.signum() == b.signum();
        match (self, next) {
            (Turned::Lines(a), Turned::Lines(b)) if same(a, b) => {
                Some(Turned::Lines(a.saturating_add(b)))
            }
            (Turned::Pages(a), Turned::Pages(b)) if same(a, b) => {
                Some(Turned::Pages(a.saturating_add(b)))
            }
            _ => None,
        }
    }
}

/// `inputs`, as they come, those of a burst of the wheel one after another
/// taken as one, as `then` joins two of them (`Turned::then`). The next one
/// is looked at only after one of the wheel's (`turned`): nothing else is
/// read ahead of its turn, what an edit in `$EDITOR` does with what comes
/// meanwhile is as it was.
pub fn bursts<T>(
    inputs: impl IntoIterator<Item = T>,
    turned: impl Fn(&T) -> bool,
    then: impl Fn(&T, &T) -> Option<T>,
) -> impl Iterator<Item = T> {
    let mut inputs = inputs.into_iter().peekable();
    std::iter::from_fn(move || {
        let mut input = inputs.next()?;
        while turned(&input) {
            let Some(both) = inputs.peek().and_then(|next| then(&input, next)) else {
                break;
            };
            inputs.next();
            input = both;
        }
        Some(input)
    })
}

/// A place the wheel scrolls, by where it was drawn (`App::scrolls_in`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wheeled {
    /// The banner, open.
    Banner,
    Patches,
    /// The middle, or the half of it split in two that the cursor is in;
    /// and the other half.
    Middle,
    Beside,
    Notes,
    /// The stream of the comment the agent works on, read in place: over
    /// the middle, while it is open.
    Stream,
    /// The list of the tree, the stacks, the runs, the versions or the
    /// history.
    Picks,
    /// History…'s stack diff.
    HistDiff,
    /// A text, or interdiffs, on a screen of their own.
    Text,
    Transcript,
    /// The review's list, and its pane on the right.
    ReviewList,
    ReviewMain,
    /// What the search found.
    Found,
    /// What a submit to Phabricator sends, for your review.
    #[cfg(feature = "moz-phab")]
    Submit,
    /// The view of why Move HEAD does not move HEAD: its list, and its pane
    /// on the right.
    WhyList,
    WhyMain,
    /// The rows of the Configure screen.
    Settings,
    Menu,
    /// What `?` says.
    Help,
    /// A reference's preview.
    Preview,
    /// The box of the comment being written.
    Editor,
}

impl Wheeled {
    /// What stays where the wheel left it once the wheel scrolled this
    /// place (`App::free`): a place with a pick, or a cursor, that its
    /// draw keeps in sight; the middle, for either half of it. None for a
    /// place with neither, for the box of the comment being written, which
    /// keeps its cursor in it, and for a menu, which keeps its own.
    fn stays(self) -> Option<Wheeled> {
        match self {
            Wheeled::Beside => Some(Wheeled::Middle),
            Wheeled::Banner
            | Wheeled::Patches
            | Wheeled::Middle
            | Wheeled::Notes
            | Wheeled::Picks
            | Wheeled::HistDiff
            | Wheeled::ReviewList
            | Wheeled::ReviewMain
            | Wheeled::Found
            | Wheeled::WhyList
            | Wheeled::Settings => Some(self),
            #[cfg(feature = "moz-phab")]
            Wheeled::Submit => Some(self),
            Wheeled::Stream
            | Wheeled::Text
            | Wheeled::Transcript
            | Wheeled::WhyMain
            | Wheeled::Menu
            | Wheeled::Help
            | Wheeled::Preview
            | Wheeled::Editor => None,
        }
    }
}

/// The lines `turned` is in `area`: a page its height, a line less.
fn lines_of(turned: Turned, area: Rect) -> isize {
    let page = (area.height as isize - 1).max(1);
    match turned {
        Turned::Lines(n) => n as isize,
        Turned::Pages(n) => n as isize * page,
    }
}

/// Whether `spot` is a line a cursor goes on, one of a pane's or a list's
/// rows, which a click picks: not a box, a button, nor a pane's header,
/// the stack's line over the patches or the comments' over them, which
/// the rows scroll under.
fn row_kind(spot: Spot) -> bool {
    matches!(
        spot,
        Spot::Patch(Some(_))
            | Spot::File(_)
            | Spot::HeadRow
            | Spot::Row(_)
            | Spot::Note(_)
            | Spot::Pick(_)
            | Spot::HistRow(_)
            | Spot::BannerLine(_)
            | Spot::ReviewLine(_)
            | Spot::ReviewRow(_)
            | Spot::ReviewStop(_)
            | Spot::Found(_)
            | Spot::WhyLine(_)
            | Spot::Setting(..)
    ) || submit_line(spot)
}

/// Whether `spot` is a line of what a submit sends, for your review.
fn submit_line(spot: Spot) -> bool {
    #[cfg(feature = "moz-phab")]
    if matches!(spot, Spot::SubmitLine(_)) {
        return true;
    }
    let _ = spot;
    false
}

/// `top` moved `n` lines down (up, below 0): from 0 to `last` at most.
pub(super) fn moved(top: usize, n: isize, last: usize) -> usize {
    top.saturating_add_signed(n).min(last)
}

/// What a pane's draw keeps in sight of its lines, unless the wheel left
/// its view free: nothing; lines `start..end` (a row, a row and the box of
/// the comment being written under it, an entry picked), brought into
/// sight with the least move, their first line rather than their last if
/// they are longer than the pane; or the same, once out of sight, brought
/// a third of the way down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Sight {
    Nothing,
    Span(std::ops::Range<usize>),
    Third(std::ops::Range<usize>),
}

impl Sight {
    /// Line `at` alone.
    pub(super) fn row(at: usize) -> Sight {
        Sight::Span(at..at + 1)
    }
}

/// The top of a pane `rows` high over `lines` lines, its top at `top`:
/// once the wheel turned `turned` (`wheeled`), and then, unless the view
/// is `free`, what must stay in sight in it (`in_sight`). The one way the
/// middle, the review's pane on the right and the like scroll: what is
/// pinned over the lines, or a box taking rows of the pane, is given as
/// rows less.
pub(super) fn scrolled(
    rows: usize,
    lines: usize,
    top: usize,
    turned: Option<isize>,
    free: bool,
    sight: &Sight,
) -> usize {
    let top = wheeled(rows, lines, top, turned);
    if free {
        top
    } else {
        in_sight(rows, top, sight)
    }
}

/// The top of a pane `rows` high over `lines` lines once the wheel turned
/// `turned` lines from `top`: no further than the first line on the top
/// line, and the last line on the bottom line, where the arrows stop.
pub(super) fn wheeled(rows: usize, lines: usize, top: usize, turned: Option<isize>) -> usize {
    match turned {
        Some(n) => moved(top, n, lines.saturating_sub(rows)),
        None => top,
    }
}

/// The top of a pane `rows` high, its top at `top`, for `sight` to be in
/// it, as `Sight` says.
pub(super) fn in_sight(rows: usize, top: usize, sight: &Sight) -> usize {
    match sight {
        Sight::Nothing => top,
        Sight::Span(s) if s.start < top => s.start,
        Sight::Span(s) if s.end > top + rows => s.end.saturating_sub(rows).min(s.start),
        Sight::Third(s) if s.start < top || s.end > top + rows => s
            .start
            .saturating_sub(rows / 3)
            .max(s.end.saturating_sub(rows))
            .min(s.start),
        Sight::Span(_) | Sight::Third(_) => top,
    }
}

impl App {
    /// The wheel turned `turned` over the cell `at` of the screen, if it is
    /// over one. While the mouse is in use (`mouse`), the place drawn there
    /// scrolls, as the module says (`scrolled_at`); over none, nothing
    /// does. Else the wheel is ↑ or ↓ for each line, pgup or pgdn for each
    /// page, as those keys are, where the cursor is.
    pub fn wheel(&mut self, at: Option<(u16, u16)>, turned: Turned) -> Effect {
        if !self.mouse {
            // The content moves, the cursor on its row of the screen
            // (`kept_row`); where it cannot, ↑↓ as ever.
            self.drawn_again();
            if self.kept_here(turned) {
                return Effect::None;
            }
            let (n, up, down) = match turned {
                Turned::Lines(n) => (n, KeyCode::Up, KeyCode::Down),
                Turned::Pages(n) => (n, KeyCode::PageUp, KeyCode::PageDown),
            };
            let code = if n < 0 { up } else { down };
            for _ in 0..n.unsigned_abs() {
                let e = self.key(KeyEvent::new(code, KeyModifiers::NONE));
                if e != Effect::None {
                    return e;
                }
            }
            return Effect::None;
        }
        let Some((x, y)) = at else {
            return Effect::None;
        };
        // On the screen as it was last drawn, as a click is, once what was
        // done since is drawn.
        self.drawn_again();
        let Some((place, area)) = self.scrolled_at(x, y) else {
            return Effect::None;
        };
        if !self.kept_row(place, area, turned) {
            self.scroll(place, lines_of(turned, area));
            self.undrawn = true;
            self.drawn_again();
            self.wheel_turn.set(None);
        }
        // What is under the mouse now: marked, or picked, as the mouse over
        // it marks it or picks it.
        self.hover(x, y);
        Effect::None
    }

    /// The place the cursor is in scrolled `turned`, the cursor kept on its
    /// row of the screen (`kept_row`): for the wheel while the mouse is not
    /// in use, and for PgUp and PgDn. Whether it was.
    pub(super) fn kept_here(&mut self, turned: Turned) -> bool {
        if !matches!(self.mode, Mode::Normal) {
            return false;
        }
        let Some((rect, _)) = self.cursor_spot(None) else {
            return false;
        };
        let Some((place, area)) = self.scrolled_at(rect.x, rect.y) else {
            return false;
        };
        if self.barred() != Some(place) {
            return false;
        }
        self.kept_row(place, area, turned)
    }

    /// `place`, drawn at `area`, scrolled `turned`, and its cursor kept on
    /// the row of the screen it was on: what the content moved under it
    /// picked, as a click there picks it. Whether it was: not where the
    /// place has no cursor drawn in it, nor where its content can move no
    /// further that way, where it is left as it was.
    fn kept_row(&mut self, place: Wheeled, area: Rect, turned: Turned) -> bool {
        if !matches!(self.mode, Mode::Normal) || place.stays().is_none() {
            return false;
        }
        let Some((rect, _)) = self.cursor_spot(Some(area)) else {
            return false;
        };
        let before = self.spots_in(area);
        let wheeled = self.wheeled.clone();
        self.scroll(place, lines_of(turned, area));
        self.undrawn = true;
        self.drawn_again();
        self.wheel_turn.set(None);
        if self.spots_in(area) == before {
            // At its end: nothing moved.
            self.wheeled = wheeled;
            self.undrawn = true;
            return false;
        }
        if let Some(spot) = self.row_spot_near(area, rect) {
            self.pick_spot(spot);
        }
        self.undrawn = true;
        true
    }

    /// Where the cursor was last drawn, and on what, in `area` or
    /// anywhere: its first line.
    fn cursor_spot(&self, area: Option<Rect>) -> Option<(Rect, Spot)> {
        let pinned = self.pinned.borrow();
        self.spots
            .borrow()
            .iter()
            .filter(|(r, s)| {
                area.is_none_or(|a| a.contains(ratatui::layout::Position::new(r.x, r.y)))
                    && !pinned.contains(r)
                    && row_kind(*s)
                    && self.on(*s)
            })
            .min_by_key(|(r, _)| (r.y, r.x))
            .copied()
    }

    /// What was drawn in `area`, where, when the screen was last drawn:
    /// but a row pinned over the rest (`pinned`).
    fn spots_in(&self, area: Rect) -> Vec<(Rect, Spot)> {
        let pinned = self.pinned.borrow();
        self.spots
            .borrow()
            .iter()
            .filter(|(r, _)| {
                area.contains(ratatui::layout::Position::new(r.x, r.y)) && !pinned.contains(r)
            })
            .copied()
            .collect()
    }

    /// The line drawn in `area` on the row of `at`, at its column if one
    /// is, else on the nearest row that has one, a line the cursor goes on.
    fn row_spot_near(&self, area: Rect, at: Rect) -> Option<Spot> {
        let spots = self.spots_in(area);
        let on_row = |y: u16| {
            let mut on = spots
                .iter()
                .rev()
                .filter(|(r, s)| row_kind(*s) && y >= r.y && y < r.y + r.height);
            let first = on.clone().next().map(|(_, s)| *s);
            on.find(|(r, _)| at.x >= r.x && at.x < r.x + r.width)
                .map(|(_, s)| *s)
                .or(first)
        };
        (0..area.height).find_map(|d| {
            [at.y.checked_add(d), at.y.checked_sub(d)]
                .into_iter()
                .flatten()
                .filter(|y| *y >= area.y && *y < area.y + area.height)
                .find_map(on_row)
        })
    }

    /// The screen drawn again away from the terminal, at the size it was
    /// last drawn, if anything was done since: for the wheel, which scrolls
    /// what is drawn, typed or not.
    fn drawn_again(&mut self) {
        if self.undrawn
            && let Some(area) = self.drawn
        {
            self.draw(&mut Buffer::empty(area));
        }
    }

    /// What the wheel scrolls at `(x, y)` of the screen as it was last
    /// drawn, and where that was drawn: the last place drawn there, on top.
    /// A box open over the screen (a menu, what `?` says, a reference's
    /// preview, the comment being written) scrolls alone, and nothing out
    /// of it does, as the mouse going by out of it moves nothing; nor does
    /// anything while a dialog is open (the ask dialog, the views', the one
    /// where accept is typed) or a line is typed, which do not scroll. The
    /// stream read in place scrolls over the middle, a patch or HEAD being
    /// moved over the patches, and nothing elsewhere.
    fn scrolled_at(&self, x: u16, y: u16) -> Option<(Wheeled, Rect)> {
        let at = ratatui::layout::Position::new(x, y);
        let (area, place) = self
            .scrolls
            .borrow()
            .iter()
            .rev()
            .find(|(r, _)| r.contains(at))
            .copied()?;
        let alone = |only: Wheeled| (place == only).then_some((place, area));
        match &self.mode {
            Mode::Normal => Some((place, area)),
            Mode::Menu(_) => alone(Wheeled::Menu),
            Mode::Help { .. } => alone(Wheeled::Help),
            Mode::Preview(_) => alone(Wheeled::Preview),
            Mode::Edit(_) => alone(Wheeled::Editor),
            Mode::Stream { .. } => alone(Wheeled::Middle).map(|(_, area)| (Wheeled::Stream, area)),
            Mode::Moving { .. } | Mode::MovingHead { .. } => alone(Wheeled::Patches),
            Mode::Ask(_)
            | Mode::Views(_)
            | Mode::Protected(_)
            | Mode::Bug(_)
            | Mode::Lines(_)
            | Mode::Prompt(_)
            | Mode::Find(_) => None,
        }
    }

    /// `place` scrolled `lines` down (up, below 0). What its keys scroll in
    /// place, at once, as they do: the stream, a reference's preview, the
    /// comment being written. Anything else as it is drawn next, its view
    /// moved by them (`turned`); one with a pick or a cursor then stays
    /// where the wheel left it until the next key (`free`).
    fn scroll(&mut self, place: Wheeled, lines: isize) {
        match place {
            Wheeled::Stream => {
                let page = (self.body_h / 2).max(5);
                let all = match &self.mode {
                    Mode::Stream { change, id, .. } => self
                        .busy()
                        .get(&(change.clone(), id.clone()))
                        .map_or(0, |(_, run)| ask::tail(&self.db, run, usize::MAX).len()),
                    _ => return,
                };
                // Lines up from its end: down goes towards its end, and no
                // further up than its start, as the keys go.
                if let Mode::Stream { up, .. } = &mut self.mode {
                    *up = moved(*up, -lines, all.saturating_sub(page));
                }
            }
            Wheeled::Preview => {
                if let Mode::Preview(p) = &mut self.mode {
                    p.top = moved(p.top, lines, p.lines.len().saturating_sub(1));
                }
            }
            Wheeled::Editor => {
                if let Mode::Edit(e) = &mut self.mode {
                    e.ed.scroll(lines);
                }
            }
            _ => {
                if let Mode::Menu(m) = &mut self.mode
                    && place == Wheeled::Menu
                {
                    m.wheeled = true;
                }
                if let Some(p) = place.stays()
                    && !self.free(p)
                {
                    self.wheeled.push((self.screen, p));
                }
                self.wheel_turn.set(Some((place, lines)));
            }
        }
    }

    /// The lines the wheel turned over `place`, once: for its view to move
    /// by as it is drawn.
    pub(super) fn turned(&self, place: Wheeled) -> Option<isize> {
        let (_, lines) = self.wheel_turn.get().filter(|(p, _)| *p == place)?;
        self.wheel_turn.set(None);
        Some(lines)
    }

    /// Whether `place` stays where the wheel left it: the wheel scrolled it
    /// on this screen since the last key, and what it picked is in sight or
    /// not. Else its draw keeps that in sight, as ever.
    pub(super) fn free(&self, place: Wheeled) -> bool {
        self.wheeled.contains(&(self.screen, place))
    }

    /// That `place` is drawn at `area` of the screen: what the wheel scrolls
    /// there, but where something drawn later is.
    pub(super) fn scrolls_in(&self, area: Rect, place: Wheeled) {
        if !area.is_empty() {
            self.scrolls.borrow_mut().push((area, place));
        }
    }

    /// That `place` is drawn at `(x, y)` of `area`, `w` by `h`, as much of
    /// it as `area` holds: a box, as `spot_in` has it.
    pub(super) fn scrolls_on(
        &self,
        area: Rect,
        (x, y, w, h): (usize, usize, usize, usize),
        place: Wheeled,
    ) {
        let w = w.min((area.width as usize).saturating_sub(x));
        let h = h.min((area.height as usize).saturating_sub(y));
        if w > 0 && h > 0 {
            self.scrolls_in(
                Rect::new(area.x + x as u16, area.y + y as u16, w as u16, h as u16),
                place,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_the_same_way_in_the_same_unit_are_one_turn_and_no_others_are() {
        assert_eq!(
            Turned::Lines(2).then(Turned::Lines(3)),
            Some(Turned::Lines(5))
        );
        assert_eq!(
            Turned::Lines(-1).then(Turned::Lines(-1)),
            Some(Turned::Lines(-2))
        );
        assert_eq!(
            Turned::Pages(1).then(Turned::Pages(1)),
            Some(Turned::Pages(2))
        );
        // The other way: down then up at the end is not the difference.
        assert_eq!(Turned::Lines(3).then(Turned::Lines(-1)), None);
        assert_eq!(Turned::Lines(1).then(Turned::Pages(1)), None);
    }

    #[test]
    fn a_burst_is_one_turn_and_nothing_else_is_read_ahead_of_its_turn() {
        // Numbers for inputs, those below 0 turns of the wheel, added up.
        let read = std::cell::Cell::new(0);
        let inputs = [-1, -2, 5, 6, -3]
            .into_iter()
            .inspect(|_| read.set(read.get() + 1));
        let mut b = bursts(inputs, |i: &i32| *i < 0, |a, b| (*b < 0).then_some(a + b));
        // The burst: the input after it read to find its end.
        assert_eq!((b.next(), read.get()), (Some(-3), 3));
        // Not the wheel's: the one after it not read yet.
        assert_eq!((b.next(), read.get()), (Some(5), 3));
        assert_eq!((b.next(), read.get()), (Some(6), 4));
        assert_eq!((b.next(), b.next()), (Some(-3), None));
    }

    #[test]
    fn the_wheel_stops_with_the_last_line_on_the_bottom_line() {
        assert_eq!(wheeled(10, 30, 0, Some(5)), 5);
        assert_eq!(wheeled(10, 30, 15, Some(100)), 20);
        assert_eq!(wheeled(10, 30, 15, Some(-100)), 0);
        assert_eq!(wheeled(10, 6, 0, Some(3)), 0);
        assert_eq!(wheeled(10, 30, 7, None), 7);
    }

    #[test]
    fn free_the_view_stays_where_the_wheel_left_it() {
        assert_eq!(scrolled(10, 30, 0, Some(15), true, &Sight::row(2)), 15);
        assert_eq!(scrolled(10, 30, 15, None, true, &Sight::row(2)), 15);
    }

    #[test]
    fn else_what_must_stay_in_sight_comes_with_the_least_move() {
        // Below: on the bottom line; above: on the top line; in sight: kept.
        assert_eq!(scrolled(10, 30, 0, Some(15), false, &Sight::row(2)), 2);
        assert_eq!(scrolled(10, 30, 0, None, false, &Sight::row(14)), 5);
        assert_eq!(scrolled(10, 30, 3, None, false, &Sight::row(8)), 3);
        assert_eq!(in_sight(10, 0, &Sight::Span(12..15)), 5);
        assert_eq!(in_sight(10, 20, &Sight::Nothing), 20);
        // Longer than the pane: its first line on the top line.
        assert_eq!(in_sight(10, 0, &Sight::Span(12..40)), 12);
        assert_eq!(in_sight(10, 30, &Sight::Span(12..40)), 12);
    }

    #[test]
    fn a_third_down_once_out_of_sight() {
        assert_eq!(in_sight(9, 0, &Sight::Third(20..21)), 17);
        assert_eq!(in_sight(9, 30, &Sight::Third(20..21)), 17);
        assert_eq!(in_sight(9, 15, &Sight::Third(20..21)), 15);
        // With a box under it, as low as the box fits.
        assert_eq!(in_sight(9, 0, &Sight::Third(20..28)), 19);
    }
}
