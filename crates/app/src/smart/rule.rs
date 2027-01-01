//! One rule: its field, its test, and what it's compared with.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use gtk::glib;
use jiff::civil::Date;
use seidr_core::smart::{Field, FieldType, Given, Rule, Shape, Test, number_text, typed_number};
use seidr_i18n::tr;

use super::words::{self, Names};
use crate::widgets;

/// What's typed or chosen, or None if it won't do.
type Read = Box<dyn Fn() -> Option<Given>>;

struct Editing {
    rule: RefCell<Rule>,
    names: Names,
    fields: adw::ComboRow,
    tests: adw::ComboRow,
    /// What `tests` lists.
    offered: RefCell<Vec<Test>>,
    group: adw::PreferencesGroup,
    values: RefCell<(Vec<gtk::Widget>, Option<Read>)>,
    wrong: gtk::Label,
    /// The lists are being filled, not chosen from.
    telling: Cell<bool>,
}

fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

fn words_of(all: impl IntoIterator<Item = String>) -> gtk::StringList {
    let list = gtk::StringList::new(&[]);
    all.into_iter().for_each(|s| list.append(&s));
    list
}

fn combo(title: &str, search: bool) -> adw::ComboRow {
    let row = adw::ComboRow::builder().title(title).enable_search(search).build();
    if search {
        row.set_expression(Some(gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            gtk::Expression::NONE,
            "string",
        )));
        row.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
    }
    row
}

/// `then` gets it once it's right and Done is pressed. `wrong`: say at once that there's something the matter with it.
pub fn edit(over: &impl IsA<gtk::Widget>, rule: Rule, names: Names, wrong: bool, then: impl Fn(Rule) + 'static) {
    let this = Rc::new(Editing {
        rule: RefCell::new(rule),
        names,
        fields: combo(tr!(smart_field), true),
        tests: combo(tr!(smart_test), false),
        offered: RefCell::default(),
        group: adw::PreferencesGroup::new(),
        values: RefCell::default(),
        wrong: gtk::Label::builder()
            .label(tr!(smart_problem_value))
            .wrap(true)
            .xalign(0.0)
            .css_classes(["error"])
            .accessible_role(gtk::AccessibleRole::Alert)
            .visible(wrong)
            .build(),
        telling: Cell::new(true),
    });
    this.fields.set_model(Some(&words_of(Field::ALL.iter().map(|f| words::field(*f).into()))));
    this.group.add(&this.fields);
    this.group.add(&this.tests);
    let field = Field::of(&this.rule.borrow().field).unwrap_or(Field::Artist);
    this.fields.set_selected(Field::ALL.iter().position(|f| *f == field).unwrap_or_default() as u32);
    this.show_tests();
    this.show_value();
    this.telling.set(false);

    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    // First, where it's always in sight.
    content.append(&this.wrong);
    content.append(&this.group);
    for edge in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        content.set_property(edge, 12);
    }
    let cancel = gtk::Button::builder().label(tr!(common_cancel)).can_shrink(true).build();
    let done =
        gtk::Button::builder().label(tr!(playlist_done)).can_shrink(true).css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&done);
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&content).build();
    let whole = adw::ToolbarView::builder().content(&scroller).build();
    whole.add_top_bar(&header);
    let dialog = adw::Dialog::builder()
        .title(tr!(smart_rule_title))
        .content_width(460)
        // Room for the most rows there can be: it doesn't grow with them.
        .content_height(360)
        .child(&whole)
        .default_widget(&done)
        .build();

    let weak = Rc::downgrade(&this);
    this.fields.connect_selected_notify(move |row| {
        if let Some(this) = weak.upgrade().filter(|this| !this.telling.get()) {
            this.pick_field(Field::ALL[row.selected() as usize % Field::ALL.len()]);
        }
    });
    let weak = Rc::downgrade(&this);
    this.tests.connect_selected_notify(move |row| {
        if let Some(this) = weak.upgrade().filter(|this| !this.telling.get())
            && let Some(test) = this.offered.borrow().get(row.selected() as usize).copied()
        {
            this.pick_test(test);
        }
    });
    cancel.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| _ = dialog.close()
    ));
    let fields: gtk::Widget = this.fields.clone().upcast();
    let this_first = this.values.borrow().0.first().cloned();
    // Holds `this` for as long as the dialog's there.
    done.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| match this.built() {
            Some(rule) => {
                dialog.close();
                then(rule);
            }
            None => this.wrong.set_visible(true),
        }
    ));
    let first = if wrong { this_first } else { Some(fields) };
    dialog.set_focus(first.as_ref());
    dialog.present(Some(over));
}

impl Editing {
    fn field(&self) -> Field {
        Field::of(&self.rule.borrow().field).unwrap_or(Field::Artist)
    }

    fn show_tests(&self) {
        let now = Test::of(&self.rule.borrow().test);
        let tests: Vec<_> = self.field().offered(now).collect();
        let before = self.telling.replace(true);
        self.tests.set_model(Some(&words_of(tests.iter().map(|t| words::test(*t).into()))));
        self.tests.set_selected(tests.iter().position(|t| Some(*t) == now).unwrap_or_default() as u32);
        self.offered.replace(tests);
        self.telling.set(before);
    }

    /// Another field starts afresh.
    fn pick_field(&self, field: Field) {
        if field == self.field() {
            return;
        }
        let test = field.offered(None).next().unwrap_or(Test::Is);
        self.rule.replace(Rule::starting(field, test, today()));
        self.show_tests();
        self.show_value();
        self.wrong.set_visible(false);
    }

    fn pick_test(&self, test: Test) {
        let before = self.rule.borrow().clone();
        let next = before.with_test(test, today());
        // Whatever's typed stays if it still fits.
        let fits = Test::of(&before.test).is_some_and(|t| t.shape() == test.shape());
        self.rule.replace(next);
        if !fits {
            self.show_value();
            self.wrong.set_visible(false);
        }
    }

    /// The rule as it's been made, if it'll do.
    fn built(&self) -> Option<Rule> {
        let given = self.values.borrow().1.as_ref()?()?;
        let rule = self.rule.borrow().clone();
        let test = Test::of(&rule.test)?;
        // Left as it was, it stays as it was written.
        if Given::read(self.field().kind(), test, &rule.value).as_ref() == Some(&given) {
            return Some(rule).filter(|r| !r.is_senseless());
        }
        Some(Rule { value: given.write(), ..rule }).filter(|r| !r.is_senseless())
    }

    fn show_value(&self) {
        let (field, rule) = (self.field(), self.rule.borrow().clone());
        let shape = Test::of(&rule.test).map_or(Shape::One, Test::shape);
        let now = Test::of(&rule.test).and_then(|t| Given::read(field.kind(), t, &rule.value));
        let kind = field.kind();
        let (rows, read): (Vec<gtk::Widget>, Read) = match (shape, now) {
            (Shape::Nothing, _) => (vec![], Box::new(|| Some(Given::Bool(true)))),
            (Shape::Days, now) => {
                let row = widgets::number_row(f64::from(i32::MAX));
                row.set_title(tr!(smart_days_label));
                row.set_value(if let Some(Given::Days(n)) = now { n.into() } else { 30.0 });
                let from = row.clone();
                (vec![row.upcast()], Box::new(move || Some(Given::Days(from.value() as i32))))
            }
            (Shape::Range, now) => {
                let (a, b) = match now {
                    Some(Given::Range(a, b)) => (Some(*a), Some(*b)),
                    _ => (None, None),
                };
                let (from, read_from) = self.one(tr!(smart_from), kind, a);
                let (to, read_to) = self.one(tr!(smart_to), kind, b);
                let both = move || Some(Given::Range(Box::new(read_from()?), Box::new(read_to()?)));
                (vec![from, to], Box::new(both))
            }
            (Shape::One, now) => {
                let (row, read) = self.one(tr!(smart_value), kind, now);
                (vec![row], read)
            }
        };
        let (old, _) = self.values.replace((vec![], None));
        old.iter().for_each(|row| self.group.remove(row));
        rows.iter().for_each(|row| self.group.add(row));
        self.values.replace((rows, Some(read)));
    }

    /// A row for one value.
    fn one(&self, title: &str, kind: FieldType, now: Option<Given>) -> (gtk::Widget, Read) {
        match kind {
            FieldType::Text | FieldType::Number => {
                let number = kind == FieldType::Number;
                let text = match now {
                    Some(Given::Text(text)) => text,
                    Some(Given::Number(n)) => number_text(n),
                    _ => String::new(),
                };
                let row = adw::EntryRow::builder().title(title).text(text).activates_default(true).build();
                if number {
                    row.set_input_purpose(gtk::InputPurpose::Number);
                }
                let from = row.clone();
                let read = move || {
                    let text = from.text();
                    if number { typed_number(&text).map(Given::Number) } else { Some(Given::Text(text.into())) }
                };
                (row.upcast(), Box::new(read))
            }
            FieldType::Date => {
                let now = if let Some(Given::Date(d)) = now { d } else { today() };
                let (row, read) = date_row(title, now);
                (row, Box::new(move || read().map(Given::Date)))
            }
            FieldType::Bool => {
                let row = combo(title, false);
                row.set_model(Some(&words_of([tr!(smart_yes).into(), tr!(smart_no).into()])));
                row.set_selected(u32::from(now == Some(Given::Bool(false))));
                let from = row.clone();
                (row.upcast(), Box::new(move || Some(Given::Bool(from.selected() == 0))))
            }
            FieldType::Playlist => {
                let now = if let Some(Given::Playlist(id)) = now { id } else { String::new() };
                let mut ids: Vec<String> = self.names.iter().map(|(id, _)| id.clone()).collect();
                let mut said: Vec<String> = self.names.iter().map(|(_, name)| name.clone()).collect();
                if !ids.contains(&now) {
                    let first = if now.is_empty() { tr!(smart_pick_playlist) } else { tr!(smart_unknown_playlist) };
                    ids.insert(0, now.clone());
                    said.insert(0, first.into());
                }
                let row = combo(title, true);
                row.set_model(Some(&words_of(said)));
                row.set_selected(ids.iter().position(|id| *id == now).unwrap_or_default() as u32);
                let from = row.clone();
                let read = move || {
                    let id = ids.get(from.selected() as usize).filter(|id| !id.is_empty())?;
                    Some(Given::Playlist(id.clone()))
                };
                (row.upcast(), Box::new(read))
            }
        }
    }
}

/// A date typed as 2026-12-31, or picked from a calendar.
fn date_row(title: &str, now: Date) -> (gtk::Widget, impl Fn() -> Option<Date> + 'static) {
    let row = adw::EntryRow::builder().title(title).text(now.to_string()).activates_default(true).build();
    let read = |row: &adw::EntryRow| row.text().trim().parse::<Date>().ok();
    let calendar = gtk::Calendar::new();
    let show = move |calendar: &gtk::Calendar, d: Date| {
        if let Ok(at) = glib::DateTime::from_local(d.year().into(), d.month().into(), d.day().into(), 12, 0, 0.0) {
            calendar.set_date(&at);
        }
    };
    let popover = gtk::Popover::builder().child(&calendar).build();
    popover.connect_show(glib::clone!(
        #[weak]
        row,
        #[weak]
        calendar,
        move |_| show(&calendar, read(&row).unwrap_or(now))
    ));
    calendar.connect_day_selected(glib::clone!(
        #[weak]
        row,
        move |calendar| {
            let (y, m, d) = calendar.date().ymd();
            let picked = Date::new(y as i16, m as i8, d as i8).ok();
            if let Some(picked) = picked.filter(|d| read(&row) != Some(*d)) {
                row.set_text(&picked.to_string());
            }
        }
    ));
    let button = gtk::MenuButton::builder()
        .icon_name("x-office-calendar-symbolic")
        .tooltip_text(title)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .popover(&popover)
        .build();
    row.add_suffix(&button);
    let from = row.clone();
    (row.upcast(), move || read(&from))
}
