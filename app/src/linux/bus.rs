//! D-Bus: one connection for calls to the session's programs (KWin, Plasma, players, tray
//! icons), one for the system's (network, Bluetooth), each opened when first needed, and one
//! more that only listens (`listen`), so a slow listener never holds up the answer to a call.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;
use zbus::blocking::connection::Builder;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{DynamicType, OwnedValue, Value};
use zbus::{Message, message::Type};

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

fn open(b: zbus::Result<Builder<'static>>) -> Option<Connection> {
    // A program that hangs must not hang us: no call waits longer than this.
    match b.and_then(|b| b.method_timeout(Duration::from_secs(5)).build()) {
        Ok(c) => Some(c),
        Err(e) => {
            crate::log(&format!("dbus: {e}"));
            None
        }
    }
}

pub fn session() -> Option<&'static Connection> {
    static BUS: OnceLock<Option<Connection>> = OnceLock::new();
    BUS.get_or_init(|| open(Builder::session())).as_ref()
}

pub fn system() -> Option<&'static Connection> {
    static BUS: OnceLock<Option<Connection>> = OnceLock::new();
    BUS.get_or_init(|| open(Builder::system())).as_ref()
}

/// Calls a method and waits for its answer.
pub fn call<B>(bus: Option<&Connection>, name: &str, path: &str, interface: &str, method: &str, body: &B) -> Result<Message, String>
where
    B: serde::Serialize + DynamicType,
{
    let bus = bus.ok_or("no bus")?;
    bus.call_method(Some(name), path, Some(interface), method, body).map_err(|e| e.to_string())
}

/// Calls a method of one of the session's programs without waiting for it.
pub fn send<B>(name: &'static str, path: &'static str, interface: &'static str, method: &'static str, body: B)
where
    B: serde::Serialize + DynamicType + Send + 'static,
{
    std::thread::spawn(move || {
        if let Err(e) = call(session(), name, path, interface, method, &body) {
            crate::log(&format!("{method}: {e}"));
        }
    });
}

/// One property.
pub fn get(bus: Option<&Connection>, name: &str, path: &str, interface: &str, property: &str) -> Option<OwnedValue> {
    call(bus, name, path, PROPERTIES, "Get", &(interface, property)).ok()?.body().deserialize::<OwnedValue>().ok()
}

pub fn set(bus: Option<&Connection>, name: &str, path: &str, interface: &str, property: &str, value: Value<'_>) -> Result<(), String> {
    call(bus, name, path, PROPERTIES, "Set", &(interface, property, value)).map(|_| ())
}

/// Every property of an interface.
pub fn all(bus: Option<&Connection>, name: &str, path: &str, interface: &str) -> HashMap<String, OwnedValue> {
    call(bus, name, path, PROPERTIES, "GetAll", &(interface,)).ok().and_then(|m| m.body().deserialize().ok()).unwrap_or_default()
}

/// Whether a program has this name on the session's bus.
pub fn has(name: &str) -> bool {
    call(session(), "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", &(name,)).ok().and_then(|m| m.body().deserialize().ok()).unwrap_or(false)
}

pub fn text(v: &OwnedValue) -> Option<String> {
    <&str>::try_from(v).ok().map(str::to_owned)
}

/// An object's path; None for "/", which stands for no object.
pub fn path(v: &Value<'_>) -> Option<String> {
    match v {
        Value::ObjectPath(p) if p.as_str() != "/" => Some(p.to_string()),
        _ => None,
    }
}

/// The objects' paths in a list of them.
pub fn paths(v: &Value<'_>) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(path).collect(),
        _ => Vec::new(),
    }
}

/// The texts in a list of them.
pub fn texts(v: &Value<'_>) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(|t| <&str>::try_from(t).ok().map(str::to_owned)).collect(),
        _ => Vec::new(),
    }
}

/// A list of bytes (the name of a Wi-Fi network, a picture).
pub fn bytes(v: &Value<'_>) -> Vec<u8> {
    match v {
        Value::Array(a) => a.iter().filter_map(|b| u8::try_from(b).ok()).collect(),
        _ => Vec::new(),
    }
}

/// Every signal that fits one of `rules`, on a thread of its own (`bus`) until Glassbar ends.
pub fn listen(rules: &[&str], mut heard: impl FnMut(&Message) + Send + 'static) {
    // (Its queue is long: a burst of signals while one is handled must not be lost or block.)
    let bus = match Builder::session().and_then(|b| b.max_queued(1024).build()) {
        Ok(b) => b,
        Err(e) => return crate::log(&format!("dbus: {e}")),
    };
    let signals = MessageIterator::from(&bus);
    for r in rules {
        if let Err(e) = bus.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "AddMatch", &(*r,)) {
            crate::log(&format!("dbus: {r}: {e}"));
        }
    }
    let _ = std::thread::Builder::new().name("bus".into()).spawn(move || {
        for m in signals.flatten() {
            if m.message_type() == Type::Signal {
                heard(&m);
            }
        }
    });
}
