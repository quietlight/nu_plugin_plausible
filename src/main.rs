use nu_plugin::{MsgPackSerializer, serve_plugin};
use nu_plugin_plausible::PlausiblePlugin;

fn main() {
    serve_plugin(&PlausiblePlugin, MsgPackSerializer);
}
