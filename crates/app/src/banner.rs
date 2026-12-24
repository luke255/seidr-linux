use crate::config::RESOURCES;

/// The yellow wordmark on brand red, for the screens around signing in. A `gtk::Svg` is drawn as shapes, so
/// it's crisp at any scale.
pub fn new() -> adw::Clamp {
    let picture = gtk::Picture::builder()
        .paintable(&gtk::Svg::from_resource(&format!("{RESOURCES}/banner.svg")))
        .alternative_text("Seiðr")
        .build();
    // An SVG takes all the room it's given.
    adw::Clamp::builder().maximum_size(288).tightening_threshold(288).child(&picture).build()
}
