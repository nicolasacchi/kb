//! What a drawing may ask of the machine.
//!
//! A drawing of a few hundred bytes can ask for more stack than a thread has,
//! or for gigabytes of memory, and running out of either ends the whole
//! daemon. [`nesting_fits`] looks at the XML before usvg reads it, because
//! usvg follows references by recursion and without a limit. [`buffers_fit`]
//! looks at the parsed drawing before resvg paints it, because resvg gives
//! every layer and every step of a filter a buffer of its own.

use resvg::tiny_skia::{IntRect, Transform};
use resvg::usvg::filter::Filter;
use resvg::usvg::filtra_types::Primitive;
use resvg::usvg::roxmltree::{Document, Node as Xml};
use resvg::usvg::{ClipPath, Group, Mask, Node, Paint, Path, Pattern, Tree};
use simplecss::{AttributeOperator, DeclarationTokenizer, PseudoClass, StyleSheet};
use std::collections::HashMap;
use std::ops::Range;

/// Elements inside elements, counted also through references: a shape in a
/// group filled with a pattern of one shape is four deep. What diagram tools
/// write is far below. At this depth usvg needs 512 KB of stack along the most
/// expensive kind of chain, and a thread has 2 MB.
pub(crate) const MAX_DEPTH: u32 = 128;
/// Elements of a drawing once each reference is replaced by what it refers to:
/// ten patterns that use one another twice are a thousand. Each one is about a
/// kilobyte in memory.
const MAX_ELEMENTS: u64 = 250_000;
/// Rules of its style sheets times elements: each rule is held against each
/// element. A large diagram has 200 rules and 10,000 elements.
const MAX_STYLING: usize = 50_000_000;
/// Length of a style sheet times its signs, over all of them and all `style`
/// attributes. simplecss counts lines from the beginning for each value it
/// reads, so this is the time it takes: half a second at this limit. A drawing
/// exported with a class for each of 3000 shapes has half of it.
const MAX_STYLE_READING: u64 = 4_000_000_000;
/// Bytes of the buffers that exist at the same time. The heaviest thing a
/// diagram tool writes is a drop shadow around a drawing of the largest size,
/// with a filter region twice as wide and as high: 390 MB. Two books are made
/// at a time, so the daemon needs a gigabyte at worst.
const MAX_HELD: u64 = 512 * 1024 * 1024;
/// Bytes written to all buffers one after the other, which is the time a
/// drawing takes: about six seconds at this limit. It is 90 layers of the
/// largest size, and those around the parts of a diagram are only as large as
/// the parts.
const MAX_WORK: u64 = 8 * 1024 * 1024 * 1024;
/// To put a layer on the one below takes as long as to write it this often.
const COMPOSING: u64 = 4;

// Before usvg.

/// Is the drawing within [`MAX_DEPTH`] and [`MAX_ELEMENTS`] along every chain
/// of references? References that run in a circle have no end, so they do not
/// fit either.
pub(crate) fn nesting_fits(xml: &Document<'_>) -> bool {
    let elements = Element::all(xml);
    let root = xml.root_element().id().get_usize();
    // Also the walk of the style sheets goes up and down this tree.
    if elements[root].lowest > MAX_DEPTH {
        return false;
    }
    let styles: Vec<String> = xml
        .descendants()
        .filter(|node| node.has_tag_name("style"))
        .map(|node| {
            let texts = node.children().filter(Xml::is_text);
            texts.filter_map(|text| text.text()).collect()
        })
        .collect();
    let attributes = xml.descendants().filter_map(|node| node.attribute("style"));
    let reading = styles.iter().map(String::as_str).chain(attributes);
    if reading.map(style_reading).sum::<u64>() > MAX_STYLE_READING {
        return false;
    }
    let mut sheet = StyleSheet::new();
    for style in &styles {
        sheet.parse_more(style);
    }
    if sheet.rules.len().saturating_mul(elements.len()) > MAX_STYLING {
        return false;
    }
    let Some(references) = references(xml, &elements, &sheet) else {
        return false;
    };
    Graph::new(xml, elements, &references)
        .size(root)
        .is_some_and(|(depth, elements)| depth <= u64::from(MAX_DEPTH) && elements <= MAX_ELEMENTS)
}

fn style_reading(style: &str) -> u64 {
    let signs = |b: &u8| matches!(b, b'{' | b'}' | b':' | b';' | b',' | b'@');
    let signs = style.bytes().filter(signs).count();
    (style.len() as u64).saturating_mul(signs as u64)
}

/// One node of the XML, by its number. Only those that are elements count.
#[derive(Clone, Default)]
struct Element {
    /// From the root element, which has 1.
    depth: u32,
    /// The depth of the deepest element inside it.
    lowest: u32,
    /// The elements in it, with itself.
    count: u32,
    /// At least the points of all its shapes: a marker in the middle of a line
    /// is drawn at each.
    points: u32,
}

impl Element {
    fn all(xml: &Document<'_>) -> Vec<Self> {
        // The numbers of roxmltree are the positions in reading order.
        let mut all = vec![Self::default(); xml.descendants().count()];
        for node in xml.descendants().filter(Xml::is_element) {
            let above = node.parent().map_or(0, |up| all[up.id().get_usize()].depth);
            all[node.id().get_usize()] = Self {
                depth: above + 1,
                lowest: above + 1,
                count: 1,
                points: points(node),
            };
        }
        for node in xml.descendants().rev().filter(Xml::is_element) {
            let inside = all[node.id().get_usize()].clone();
            if let Some(up) = node.parent() {
                let up = &mut all[up.id().get_usize()];
                up.lowest = up.lowest.max(inside.lowest);
                up.count += inside.count;
                up.points = up.points.saturating_add(inside.points);
            }
        }
        all
    }

    fn height(&self) -> u32 {
        self.lowest + 1 - self.depth
    }
}

/// At least the points of a shape. Every point of a path takes a number, and
/// the shapes without a list of points have eight at most.
fn points(node: Xml<'_, '_>) -> u32 {
    const OF_A_SHAPE: u32 = 8;
    let list = node.attribute("d").or_else(|| node.attribute("points"));
    let numbers = list.map_or(0, |list| {
        let pieces = list.split(|c: char| !c.is_ascii_digit());
        pieces.filter(|digits| !digits.is_empty()).count()
    });
    u32::try_from(numbers).map_or(u32::MAX, |n| n.saturating_add(OF_A_SHAPE))
}

/// The elements a reference can lead to. Any other with the same id is no
/// target.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    ClipPath,
    Mask,
    Filter,
    Paint,
    Marker,
    Any,
}

impl Kind {
    /// What a property refers to, and whether the elements inside inherit it.
    fn of(property: &str) -> Option<(Self, bool)> {
        Some(match property {
            "clip-path" => (Self::ClipPath, false),
            "mask" => (Self::Mask, false),
            "filter" => (Self::Filter, false),
            "fill" | "stroke" => (Self::Paint, true),
            "marker" | "marker-start" | "marker-mid" | "marker-end" => (Self::Marker, true),
            _ => return None,
        })
    }

    fn has(self, tag: &str) -> bool {
        match self {
            Self::ClipPath => tag == "clipPath",
            Self::Mask => tag == "mask",
            Self::Filter => tag == "filter",
            Self::Paint => tag == "pattern" || is_gradient(tag),
            Self::Marker => tag == "marker",
            Self::Any => true,
        }
    }
}

fn is_gradient(tag: &str) -> bool {
    matches!(tag, "linearGradient" | "radialGradient")
}

/// Elements that are drawn only where something refers to them.
fn is_definition(tag: &str) -> bool {
    is_gradient(tag)
        || matches!(
            tag,
            "clipPath" | "mask" | "pattern" | "filter" | "marker" | "symbol"
        )
}

struct Reference<'t> {
    from: usize,
    id: &'t str,
    kind: Kind,
    /// The elements inside `from` have it too.
    inherited: bool,
    /// How often it is followed, at most.
    times: u32,
}

/// Every reference of the drawing that usvg would follow, from attributes and
/// from style sheets. Where two of them give the same property, both count.
/// `None` when they alone are more than [`MAX_ELEMENTS`].
fn references<'t>(
    xml: &'t Document<'_>,
    elements: &[Element],
    sheet: &'t StyleSheet<'_>,
) -> Option<Vec<Reference<'t>>> {
    let refers = |value: &str| value.contains("url(") || value.trim() == "inherit";
    let rules: Vec<_> = sheet
        .rules
        .iter()
        .filter(|rule| rule.declarations.iter().any(|d| refers(d.value)))
        .collect();

    let mut found: Vec<Reference<'t>> = Vec::new();
    let mut own: Vec<Range<usize>> = vec![0..0; elements.len()];
    for node in xml.descendants().filter(Xml::is_element) {
        let from = node.id().get_usize();
        let start = found.len();
        let mut from_parent = false;
        let mut property = |name: &str, value: &'t str| {
            let Some((kind, inherited)) = Kind::of(name) else {
                return;
            };
            // Of these a child takes the value of its parent only when told.
            from_parent |= !inherited && value.trim() == "inherit";
            let times = match name {
                "marker" | "marker-mid" => elements[from].points,
                _ if inherited => elements[from].count,
                _ => 1,
            };
            found.extend(addresses(value).map(|id| Reference {
                from,
                id,
                kind,
                inherited,
                times,
            }));
        };
        // An element can have two, with and without `xlink:`.
        let mut links = Vec::new();
        for attribute in node.attributes() {
            match attribute.name() {
                "href" => links.extend(attribute.value().trim_start().strip_prefix('#')),
                "style" => DeclarationTokenizer::from(attribute.value())
                    .for_each(|declared| property(declared.name, declared.value)),
                name => property(name, attribute.value()),
            }
        }
        for rule in &rules {
            if rule.selector.matches(&Styled(node)) {
                for declared in &rule.declarations {
                    property(declared.name, declared.value);
                }
            }
        }
        if from_parent {
            let above = node
                .parent()
                .map_or(0..0, |up| own[up.id().get_usize()].clone());
            for at in above {
                if !found[at].inherited && found[at].kind != Kind::Any {
                    let Reference {
                        id, kind, times, ..
                    } = found[at];
                    found.push(Reference {
                        from,
                        id,
                        kind,
                        inherited: false,
                        times,
                    });
                }
            }
        }
        // That of an `a` is there to be clicked.
        if node.tag_name().name() != "a" {
            found.extend(links.into_iter().map(|link| Reference {
                from,
                id: link.split(' ').next().unwrap_or_default(),
                kind: Kind::Any,
                inherited: false,
                times: 1,
            }));
        }
        own[from] = start..found.len();
        if found.len() as u64 > MAX_ELEMENTS {
            return None;
        }
    }
    Some(found)
}

/// The ids in a value such as `url(#a) url("#b")`, as usvg reads them.
fn addresses(value: &str) -> impl Iterator<Item = &str> {
    value.split("url(").skip(1).filter_map(|rest| {
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
        let rest = rest[quote.map_or(0, char::len_utf8)..].trim_start();
        let rest = rest.strip_prefix('#')?;
        let end = match quote {
            Some(quote) => rest.find(quote),
            None => rest.find([' ', ')']),
        };
        Some(rest[..end.unwrap_or(rest.len())].trim_end())
    })
}

/// An element as a selector sees it. The same answers as those of usvg.
struct Styled<'a, 'input>(Xml<'a, 'input>);

impl simplecss::Element for Styled<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Styled)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(Styled)
    }

    fn has_local_name(&self, name: &str) -> bool {
        self.0.tag_name().name() == name
    }

    fn attribute_matches(&self, name: &str, operator: AttributeOperator<'_>) -> bool {
        let value = self.0.attribute(name);
        value.is_some_and(|value| operator.matches(value))
    }

    fn pseudo_class_matches(&self, class: PseudoClass<'_>) -> bool {
        class == PseudoClass::FirstChild && self.prev_sibling_element().is_none()
    }
}

/// What can lead to what. The points of it are
///
/// - each element something refers to, and the root;
/// - each id with a [`Kind`], which leads to every element that has it: usvg
///   takes the first or the last, depending on the reference;
/// - the contexts of an element: what it gets from the elements around it, and
///   from those around each `use` that shows it.
#[derive(Default)]
struct Graph {
    points: Vec<Point>,
    /// The point of an element. The one after it is its context.
    of: HashMap<usize, usize>,
}

#[derive(Default)]
struct Point {
    /// Without what it leads to.
    height: u32,
    count: u32,
    ways: Vec<Way>,
}

struct Way {
    to: usize,
    /// The elements to pass before it, from the top of this one.
    above: u32,
    times: u32,
}

impl Graph {
    fn new(xml: &Document<'_>, elements: Vec<Element>, references: &[Reference<'_>]) -> Self {
        let mut graph = Self::default();
        let root = xml.root_element();
        graph.element(root.id().get_usize(), &elements);

        let mut by_id: HashMap<&str, Vec<Xml<'_, '_>>> = HashMap::new();
        for node in xml.descendants().filter(Xml::is_element) {
            if let Some(id) = node.attribute("id") {
                by_id.entry(id).or_default().push(node);
            }
        }
        // The point after an address is what surrounds the places that use it.
        let mut addresses: HashMap<(&str, Kind), usize> = HashMap::new();
        for reference in references {
            addresses
                .entry((reference.id, reference.kind))
                .or_insert_with(|| {
                    let at = graph.add();
                    graph.add();
                    for node in by_id.get(reference.id).into_iter().flatten() {
                        if reference.kind.has(node.tag_name().name()) {
                            let to = graph.element(node.id().get_usize(), &elements);
                            graph.way(at, to, 0, 1);
                            graph.way(to + 1, at + 1, 0, 1);
                        }
                    }
                    at
                });
        }

        // Of elements with properties that those inside inherit.
        let mut giving: HashMap<usize, usize> = HashMap::new();
        for reference in references.iter().filter(|r| r.inherited) {
            let at = *giving.entry(reference.from).or_insert_with(|| graph.add());
            graph.way(at, addresses[&(reference.id, reference.kind)], 0, 1);
        }
        let in_the_middle = references
            .iter()
            .any(|r| r.inherited && r.times > elements[r.from].count);

        // For each element, the nearest around it with a point, and the
        // nearest giving one.
        let mut near: Vec<(usize, Option<usize>)> = vec![(0, None); elements.len()];
        for node in xml.descendants().filter(Xml::is_element) {
            let at = node.id().get_usize();
            let up = node.parent().map(|up| up.id().get_usize());
            let (mut owner, mut giver) = up.map_or((at, None), |up| near[up]);
            if let Some(&point) = giving.get(&at) {
                if let Some(giver) = giver {
                    graph.way(point, giving[&giver], 0, 1);
                }
            }
            if node == root {
                owner = at;
            } else if let Some(&point) = graph.of.get(&at) {
                let tag = node.tag_name().name();
                let element = &elements[at];
                let around = graph.of[&owner];
                if !is_definition(tag) {
                    let above = element.depth - elements[owner].depth;
                    graph.way(around, point, above, 1);
                }
                graph.way(point + 1, around + 1, 0, 1);
                if let Some(giver) = giver {
                    graph.way(point + 1, giving[&giver], 0, 1);
                }
                // What stands in these is not painted, only its outline or
                // its numbers count.
                if !is_gradient(tag) && !matches!(tag, "clipPath" | "filter") {
                    let times = if in_the_middle {
                        element.points
                    } else {
                        element.count
                    };
                    graph.way(point, point + 1, element.height(), times);
                }
                owner = at;
            }
            if giving.contains_key(&at) {
                giver = Some(at);
            }
            near[at] = (owner, giver);
        }

        for reference in references {
            let (owner, giver) = near[reference.from];
            let from = &elements[reference.from];
            let to = addresses[&(reference.id, reference.kind)];
            // The deepest element inside may be the one that follows it.
            let reached = if reference.inherited {
                from.lowest
            } else {
                from.depth
            };
            let above = reached + 1 - elements[owner].depth;
            let around = graph.of[&owner];
            graph.way(around, to, above, reference.times);
            if reference.kind == Kind::Any {
                graph.way(to + 1, around + 1, 0, 1);
                if let Some(giver) = giver {
                    graph.way(to + 1, giving[&giver], 0, 1);
                }
            }
        }
        graph
    }

    fn add(&mut self) -> usize {
        self.points.push(Point::default());
        self.points.len() - 1
    }

    /// The point of an element, new or not.
    fn element(&mut self, element: usize, elements: &[Element]) -> usize {
        if let Some(&at) = self.of.get(&element) {
            return at;
        }
        let at = self.add();
        self.points[at].height = elements[element].height();
        self.points[at].count = elements[element].count;
        self.add();
        self.of.insert(element, at);
        at
    }

    fn way(&mut self, from: usize, to: usize, above: u32, times: u32) {
        self.points[from].ways.push(Way { to, above, times });
    }

    /// How deep an element is and how many it holds, with all that is behind
    /// its references. `None` when they run in a circle. No recursion: this is
    /// what decides if there may be one.
    fn size(&self, element: usize) -> Option<(u64, u64)> {
        #[derive(Clone, Copy)]
        enum State {
            New,
            Open,
            Done(u64, u64),
        }
        let first = self.of[&element];
        let mut states = vec![State::New; self.points.len()];
        states[first] = State::Open;
        let mut open = vec![(first, 0)];
        while let Some((at, next)) = open.last_mut() {
            let point = &self.points[*at];
            if let Some(way) = point.ways.get(*next) {
                *next += 1;
                match states[way.to] {
                    State::New => {
                        states[way.to] = State::Open;
                        open.push((way.to, 0));
                    }
                    State::Open => return None,
                    State::Done(..) => {}
                }
                continue;
            }
            let (mut depth, mut count) = (u64::from(point.height), u64::from(point.count));
            for way in &point.ways {
                if let State::Done(deep, many) = states[way.to] {
                    // The contexts and the ids are no elements: nothing behind
                    // them, nothing to pass.
                    if many > 0 {
                        depth = depth.max(u64::from(way.above) + deep);
                    }
                    count = count.saturating_add(many.saturating_mul(u64::from(way.times)));
                }
            }
            states[*at] = State::Done(depth, count);
            open.pop();
        }
        match states[first] {
            State::Done(depth, count) => Some((depth, count)),
            _ => None,
        }
    }
}

// Before resvg.

/// Can resvg paint the drawing on a page of this size within [`MAX_HELD`] and
/// [`MAX_WORK`]? The walk is the one resvg makes, and the size of each
/// buffer is computed as it computes it.
pub(crate) fn buffers_fit(tree: &Tree, fit: Transform, width: u32, height: u32) -> bool {
    let page = bytes(width, height);
    let mut cost = Cost { done: page };
    Area::of(width, height)
        .and_then(|area| cost.nodes(tree.root(), &area, fit).ok())
        .is_some_and(|held| page + held <= MAX_HELD)
}

/// More than [`MAX_WORK`].
struct TooMuch;

type Held = Result<u64, TooMuch>;

struct Cost {
    /// Bytes written so far.
    done: u64,
}

/// Where in the coordinates of a buffer something can be drawn.
struct Area {
    /// The limit of a layer with a filter: the page, and twice its size around
    /// it.
    filtered: IntRect,
    /// The limit of one without.
    plain: IntRect,
}

impl Area {
    fn of(width: u32, height: u32) -> Option<Self> {
        let (w, h) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
        Some(Self {
            filtered: IntRect::from_xywh(
                w.checked_mul(-2)?,
                h.checked_mul(-2)?,
                width.checked_mul(5)?,
                height.checked_mul(5)?,
            )?,
            plain: IntRect::from_xywh(0, 0, width, height)?,
        })
    }
}

/// A buffer of four bytes for each pixel.
fn bytes(width: u32, height: u32) -> u64 {
    (u64::from(width) * u64::from(height)).saturating_mul(4)
}

/// The buffer of an isolated group: its size, the area inside it and the
/// transform into it. `None` when nothing of the group can be seen.
fn layer(group: &Group, area: &Area, transform: Transform) -> Option<(IntRect, Area, Transform)> {
    let filtered = !group.filters().is_empty();
    // A filter works on content that is not turned; the rest of the transform
    // comes after it.
    let turned_back = if filtered {
        let sx = transform.sx.hypot(transform.ky);
        let sy = transform.kx.hypot(transform.sy);
        Transform::from_row(
            transform.sx / sx,
            transform.ky / sx,
            transform.kx / sy,
            transform.sy / sy,
            0.0,
            0.0,
        )
        .invert()?
    } else {
        Transform::identity()
    };
    let around = Area {
        filtered: area
            .filtered
            .to_rect()
            .transform(turned_back)?
            .round_out()?,
        plain: area.plain.to_rect().transform(turned_back)?.round_out()?,
    };
    let transform = turned_back.pre_concat(transform);
    let content = group.layer_bounding_box()?.transform(transform)?;
    let (x, y) = (content.x().floor() as i32, content.y().floor() as i32);
    let (w, h) = (
        content.width().ceil() as u32,
        content.height().ceil() as u32,
    );
    let own = if filtered {
        IntRect::from_xywh(x, y, w.max(1), h.max(1))?.intersect(&around.filtered)?
    } else {
        IntRect::from_xywh(
            x.checked_sub(2)?,
            y.checked_sub(2)?,
            w.checked_add(4)?,
            h.checked_add(4)?,
        )?
        .intersect(&around.plain)?
    };
    let inside = Area {
        filtered: around
            .filtered
            .translate(own.x().checked_neg()?, own.y().checked_neg()?)?,
        plain: IntRect::from_xywh(0, 0, own.width(), own.height())?,
    };
    let shift = Transform::from_translate(-(own.x() as f32), -(own.y() as f32));
    Some((own, inside, shift.pre_concat(transform)))
}

/// Each function gives the bytes that are held at the worst moment while its
/// part is painted, besides those held already.
impl Cost {
    fn write(&mut self, bytes: u64) -> Result<(), TooMuch> {
        self.done = self.done.saturating_add(bytes);
        if self.done > MAX_WORK {
            return Err(TooMuch);
        }
        Ok(())
    }

    fn nodes(&mut self, parent: &Group, area: &Area, transform: Transform) -> Held {
        let mut most = 0;
        for node in parent.children() {
            most = most.max(match node {
                Node::Group(group) => self.group(group, area, transform)?,
                Node::Path(path) => self.path(path, area, transform)?,
                Node::Text(text) => self.group(text.flattened(), area, transform)?,
                // Unpacked each time it is shown.
                Node::Image(image) if image.is_visible() => {
                    let size = bytes(image.size().width() as u32, image.size().height() as u32);
                    self.write(size)?;
                    size
                }
                Node::Image(_) => 0,
            });
        }
        Ok(most)
    }

    fn group(&mut self, group: &Group, area: &Area, transform: Transform) -> Held {
        let transform = transform.pre_concat(group.transform());
        if !group.should_isolate() {
            return self.nodes(group, area, transform);
        }
        let Some((own, inside, transform)) = layer(group, area, transform) else {
            return Ok(0);
        };
        let (width, height) = (own.width(), own.height());
        let size = bytes(width, height);
        self.write(COMPOSING * size)?;
        let mut most = self.nodes(group, &inside, transform)?;
        for filter in group.filters() {
            most = most.max(self.filter(filter, transform, width, height)?);
        }
        if let Some(clip) = group.clip_path() {
            most = most.max(self.clip(clip, transform, size)?);
        }
        if let Some(mask) = group.mask() {
            most = most.max(self.mask(mask, &inside, transform, size)?);
        }
        Ok(size + most)
    }

    fn filter(&mut self, filter: &Filter, transform: Transform, width: u32, height: u32) -> Held {
        let (sx, sy) = transform.get_scale();
        let scale = filtra::Transform::new(sx, sy, transform.tx, transform.ty);
        let size = bytes(width, height);
        let mut images = 0;
        for (node, place) in filter.nodes().iter().zip(filter.subregions()) {
            // What a pixel costs against one that is only copied.
            let work = match &node.primitive {
                Primitive::Turbulence(noise) => 4 * u64::from(noise.num_octaves.unsigned_abs()),
                Primitive::ConvolveMatrix(kernel) => {
                    u64::from(kernel.order_x) * u64::from(kernel.order_y)
                }
                Primitive::Image(root) => {
                    let into = Transform::from_row(
                        sx,
                        0.0,
                        0.0,
                        sy,
                        place.x * sx + transform.tx,
                        place.y * sy + transform.ty,
                    );
                    let page = IntRect::from_xywh(0, 0, width, height);
                    if let Some((filtered, plain)) = page.zip(page) {
                        let area = Area { filtered, plain };
                        images = images.max(self.nodes(root, &area, into)?);
                    }
                    1
                }
                _ => 1,
            };
            self.write(size.saturating_mul(work.max(1)))?;
        }
        let plan = filtra::Plan::new(filter, scale, width, height);
        let buffers = (plan.buffer_count() as u64).saturating_mul(plan.buffer_size() * 4);
        Ok(buffers + images)
    }

    /// `size` is that of the layer, which the buffer of a clip path has too.
    fn clip(&mut self, clip: &ClipPath, transform: Transform, size: u64) -> Held {
        self.write(COMPOSING * size)?;
        let transform = transform.pre_concat(clip.transform());
        let mut most = self.clipping(clip.root(), transform, size)?;
        if let Some(next) = clip.clip_path() {
            most = most.max(self.clip(next, transform, size)?);
        }
        Ok(size + most.max(size / 4))
    }

    /// The content of a clip path gets a layer only for a clip path of its own.
    fn clipping(&mut self, parent: &Group, transform: Transform, size: u64) -> Held {
        let mut most = 0;
        for node in parent.children() {
            let group = match node {
                Node::Group(group) => group,
                Node::Text(text) => text.flattened(),
                Node::Path(_) | Node::Image(_) => continue,
            };
            let transform = transform.pre_concat(group.transform());
            let mut held = self.clipping(group, transform, size)?;
            if let Some(clip) = group.clip_path() {
                self.write(COMPOSING * size)?;
                held = size + held.max(self.clip(clip, transform, size)?);
            }
            most = most.max(held);
        }
        Ok(most)
    }

    fn mask(&mut self, mask: &Mask, area: &Area, transform: Transform, size: u64) -> Held {
        if !mask.root().has_children() {
            return Ok(0);
        }
        // One buffer of colours, and one of a byte for each pixel.
        let own = size + size / 4;
        self.write(COMPOSING * own)?;
        let mut most = self.nodes(mask.root(), area, transform)?;
        if let Some(next) = mask.mask() {
            most = most.max(self.mask(next, area, transform, size)?);
        }
        Ok(own + most)
    }

    fn path(&mut self, path: &Path, area: &Area, transform: Transform) -> Held {
        if !path.is_visible() {
            return Ok(0);
        }
        let paints = [
            path.fill().map(|f| f.paint()),
            path.stroke().map(|s| s.paint()),
        ];
        let mut most = 0;
        for paint in paints.into_iter().flatten() {
            if let Paint::Pattern(pattern) = paint {
                most = most.max(self.pattern(pattern, area, transform)?);
            }
        }
        Ok(most)
    }

    /// One tile of a pattern. It is as large as it is written, also where only
    /// a corner of it shows.
    fn pattern(&mut self, pattern: &Pattern, area: &Area, transform: Transform) -> Held {
        let (sx, sy) = transform.pre_concat(pattern.transform()).get_scale();
        let rect = pattern.rect();
        let width = (rect.width() * sx).round() as u32;
        let height = (rect.height() * sy).round() as u32;
        let size = bytes(width, height);
        self.write(size)?;
        let Some(plain) = IntRect::from_xywh(0, 0, width, height) else {
            return Ok(0);
        };
        let tile = Area {
            filtered: area.filtered,
            plain,
        };
        let scale =
            Transform::from_scale(width as f32 / rect.width(), height as f32 / rect.height());
        Ok(size + self.nodes(pattern.root(), &tile, scale)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::{is_drawable, png};
    use std::fmt::Write as _;

    fn svg(body: &str) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 40 40"><rect width="9" height="9"/>{body}</svg>"##
        )
    }

    /// The content of a drawing with so many links.
    type Chain = fn(usize) -> String;

    /// Drawings with their links in a chain, one for each way in which usvg
    /// goes from one element to another.
    const CHAINS: [(&str, Chain); 13] = [
        ("groups", |links| {
            let open = r#"<g opacity=".9">"#.repeat(links);
            format!("{open}{RECT}{}", "</g>".repeat(links))
        }),
        ("words", |links| {
            let (open, close) = ("<tspan>".repeat(links), "</tspan>".repeat(links));
            format!("<text y=\"20\">{open}Egon{close}</text>")
        }),
        ("a clip path of a clip path", |links| {
            linked(links, "clip-path", |own, next| {
                format!(r#"<clipPath id="{own}" clip-path="url(#{next})">{RECT}</clipPath>"#)
            })
        }),
        ("a clip path of the content of one", |links| {
            linked(links, "clip-path", |own, next| {
                format!(
                    r#"<clipPath id="{own}"><rect width="9" height="9" clip-path="url('#{next}')"/></clipPath>"#
                )
            })
        }),
        ("a mask of a mask", |links| {
            linked(links, "mask", |own, next| {
                format!(r#"<mask id="{own}" mask="url( #{next} )">{RECT}</mask>"#)
            })
        }),
        ("a pattern in a pattern", |links| {
            linked(links, "fill", |own, next| {
                format!(
                    r#"<pattern id="{own}" width="4" height="4" patternUnits="userSpaceOnUse"><path d="M0 0h3v3z" style="fill:url(#{next}) red"/></pattern>"#
                )
            })
        }),
        ("a pattern in the stroke of a text", |links| {
            linked(links, "fill", |own, next| {
                format!(
                    r#"<pattern id="{own}" width="4" height="4" patternUnits="userSpaceOnUse"><text y="3" font-size="4" stroke="url(#{next})">E</text></pattern>"#
                )
            })
        }),
        ("the fill of the group around it", |links| {
            linked(links, "fill", |own, next| {
                format!(
                    r#"<g fill="url(#{next})"><pattern id="{own}" width="4" height="4" patternUnits="userSpaceOnUse">{RECT}</pattern></g>"#
                )
            })
        }),
        ("a marker on a marker", |links| {
            linked(links, "marker-end", |own, next| {
                format!(
                    r#"<marker id="{own}" markerWidth="4" markerHeight="4"><path d="M0 0h3v3" style="marker-end:url(#{next})"/></marker>"#
                )
            })
        }),
        ("a picture in a filter", |links| {
            linked(links, "filter", |own, next| {
                format!(
                    r##"<filter id="{own}"><feImage href="#r{own}"/></filter><rect id="r{own}" width="9" height="9" filter="url(#{next})"/>"##
                )
            })
        }),
        ("a copy of a copy", |links| {
            let mut body = r##"<use xlink:href="#c0"/>"##.to_owned();
            for n in 0..links {
                let _ = write!(
                    body,
                    r##"<g id="c{n}"><use xlink:href="#c{}"/></g>"##,
                    n + 1
                );
            }
            body
        }),
        ("a style sheet", |links| {
            let mut body = "<style>rect { fill: none; clip-path: url(#c0) }".to_owned();
            for n in 0..links {
                let _ = write!(body, " .k{n} > path {{ clip-path: url(#c{}) }}", n + 1);
            }
            body.push_str("</style>");
            for n in 0..links {
                let _ = write!(
                    body,
                    r#"<clipPath id="c{n}" class="k k{n}"><path d="M0 0h9v9z"/></clipPath>"#
                );
            }
            body + RECT
        }),
        ("a value of the parent", |links| {
            linked(links, "clip-path", |own, next| {
                format!(
                    r#"<g clip-path="url(#{next})"><clipPath id="{own}" clip-path="inherit">{RECT}</clipPath></g>"#
                )
            })
        }),
    ];

    const RECT: &str = r#"<rect width="9" height="9"/>"#;

    /// A rectangle that starts a chain over `property`, and its links.
    fn linked(links: usize, property: &str, link: fn(&str, &str) -> String) -> String {
        let mut body = format!(r#"<path d="M0 0h9v9z" {property}="url(#c0)"/>"#);
        for n in 0..links {
            body.push_str(&link(&format!("c{n}"), &format!("c{}", n + 1)));
        }
        body
    }

    #[test]
    fn a_style_that_takes_minutes_to_read_is_refused() {
        let start = std::time::Instant::now();
        let style = "fill:red;".repeat(300_000);
        assert!(!is_drawable(
            &svg(&format!("<style>a{{{style}}}</style>")),
            None
        ));
        assert!(!is_drawable(
            &svg(&format!(r#"<g style="{style}"/>"#)),
            None
        ));
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }

    /// What the threads of the daemon have.
    fn on_a_small_stack(work: impl FnOnce() + Send + 'static) {
        let thread = std::thread::Builder::new().stack_size(2 * 1024 * 1024);
        thread.spawn(work).unwrap().join().unwrap();
    }

    #[test]
    fn a_chain_of_any_kind_is_drawn_up_to_the_limit_and_no_further() {
        on_a_small_stack(|| {
            for (name, chain) in CHAINS {
                assert!(is_drawable(&svg(&chain(8)), None), "{name}");
                let longest = (1..)
                    .take_while(|links| is_drawable(&svg(&chain(*links)), None))
                    .last()
                    .unwrap();
                assert!(longest < MAX_DEPTH as usize, "{name}: {longest}");
                assert!(png(&svg(&chain(longest)), None).is_some(), "{name}");
                assert!(!is_drawable(&svg(&chain(20_000)), None), "{name}");
            }
        });
    }

    /// What is copied has the fill of the place it is copied to. Where it shows
    /// up again behind that fill, it counts as a circle.
    #[test]
    fn a_chain_through_the_places_of_a_copy_is_refused() {
        let chain = |links: usize| {
            let own = linked(links, "fill", |own, next| {
                format!(
                    r##"<pattern id="{own}" width="4" height="4" patternUnits="userSpaceOnUse"><g fill="url(#{next})"><use href="#r"/></g></pattern>"##
                )
            });
            svg(&format!(
                r##"<defs><g id="r"><g><g><g>{RECT}</g></g></g></g></defs>{own}"##
            ))
        };
        on_a_small_stack(move || {
            assert!(is_drawable(&chain(1), None));
            for links in [30, 20_000] {
                assert!(!is_drawable(&chain(links), None));
            }
        });
    }

    #[test]
    fn references_that_run_in_a_circle_come_to_an_end() {
        on_a_small_stack(|| {
            for circle in [
                r#"<clipPath id="a" clip-path="url(#b)"><rect width="9" height="9"/></clipPath><clipPath id="b" clip-path="url(#a)"><rect width="9" height="9"/></clipPath><path d="M0 0h9v9z" clip-path="url(#a)"/>"#,
                r##"<g id="a"><use href="#b"/></g><g id="b"><use href="#a"/></g><use href="#a"/>"##,
                r#"<pattern id="a" width="4" height="4"><rect width="3" height="3" fill="url(#a)"/></pattern><path d="M0 0h9v9z" fill="url(#a)"/>"#,
                r##"<linearGradient id="a" href="#b"/><linearGradient id="b" href="#a"/><path d="M0 0h9v9z" fill="url(#a)"/>"##,
            ] {
                assert!(!is_drawable(&svg(circle), None), "{circle}");
            }
        });
    }

    /// Each one shows the next one twice: twenty lines are a million copies.
    #[test]
    fn copies_of_copies_are_counted() {
        for link in [
            (|own: &str, next: &str| {
                let half = format!(r#"<path d="M0 0h1" marker-end="url(#{next})"/>"#);
                format!(
                    r#"<marker id="{own}" markerWidth="4" markerHeight="4">{half}{half}</marker>"#
                )
            }) as fn(&str, &str) -> String,
            |own, next| {
                format!(
                    r#"<marker id="{own}" markerWidth="4" markerHeight="4"><path d="M0 0h1h1h1" marker-mid="url(#{next})"/></marker>"#
                )
            },
            |own, next| {
                let half = format!(r#"<rect width="9" height="9" clip-path="url(#{next})"/>"#);
                format!(
                    r#"<clipPath id="{own}" clipPathUnits="objectBoundingBox">{half}{half}</clipPath>"#
                )
            },
        ] {
            let property = if link("a", "b").contains("clipPath") {
                "clip-path"
            } else {
                "marker-start"
            };
            assert!(is_drawable(&svg(&linked(4, property, link)), None));
            assert!(!is_drawable(&svg(&linked(24, property, link)), None));
        }
    }

    /// A drawing of the largest size with `body` in it.
    fn large(body: &str) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 1200"><rect width="1200" height="1200" fill="#eee"/>{body}</svg>"##
        )
    }

    const FULL: &str = r#"<rect width="1200" height="1200" fill="red"/>"#;

    #[test]
    fn a_drawing_that_takes_gigabytes_is_refused_before_they_are_taken() {
        let floods: String = (0..20)
            .map(|n| format!(r#"<feFlood result="f{n}"/>"#))
            .collect();
        let merge: String = (0..20)
            .map(|n| format!(r#"<feMergeNode in="f{n}"/>"#))
            .collect();
        let layers = |n: usize| {
            format!(
                "{}{FULL}{}",
                r#"<g opacity=".9">"#.repeat(n),
                "</g>".repeat(n)
            )
        };
        for (name, body) in [
            ("a filter", format!(r#"<filter id="f" x="-2" y="-2" width="5" height="5">{floods}<feMerge>{merge}</feMerge></filter><g filter="url(#f)">{FULL}</g>"#)),
            ("layers in layers", layers(100)),
            ("layers side by side", format!(r#"<g opacity=".9">{FULL}</g>"#).repeat(500)),
            ("a tile", format!(r#"<pattern id="p" width="90000" height="90000" patternUnits="userSpaceOnUse">{FULL}</pattern><rect width="9" height="9" fill="url(#p)"/>"#)),
            ("masks", linked(60, "mask", |own, next| format!(r#"<mask id="{own}" x="0" y="0" width="1200" height="1200" maskUnits="userSpaceOnUse" mask="url(#{next})">{FULL}</mask>"#))
                .replace(r#"d="M0 0h9v9z""#, r#"d="M0 0h1200v1200H0z""#)),
            ("noise", format!(r#"<filter id="f"><feTurbulence baseFrequency=".1" numOctaves="100000"/></filter><g filter="url(#f)">{FULL}</g>"#)),
        ] {
            assert!(!is_drawable(&large(&body), None), "{name}");
        }
        assert!(is_drawable(&large(&layers(10)), None));
    }

    #[test]
    fn a_shadow_around_a_whole_drawing_is_drawn() {
        let region = r#"x="-50%" y="-50%" width="200%" height="200%""#;
        for shadow in [
            format!(
                r#"<filter id="s" {region}><feDropShadow dx="4" dy="4" stdDeviation="6"/></filter>"#
            ),
            format!(
                r#"<filter id="s" {region}><feGaussianBlur in="SourceAlpha" stdDeviation="6"/><feOffset dx="4" dy="4" result="o"/><feFlood flood-color="black" flood-opacity=".3"/><feComposite in2="o" operator="in"/><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#
            ),
        ] {
            let body = format!(r#"{shadow}<g filter="url(#s)">{FULL}</g>"#);
            assert!(is_drawable(&large(&body), None), "{shadow}");
        }
    }
}
