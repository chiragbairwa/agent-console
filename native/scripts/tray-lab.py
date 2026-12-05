#!/usr/bin/env python3
"""Listen for a tray on a private D-Bus session or activate one of its menu items."""
import sys
from pathlib import Path

from gi.repository import Gio, GLib

WATCHER = "org.kde.StatusNotifierWatcher"
ITEM = "org.kde.StatusNotifierItem"
MENU = "com.canonical.dbusmenu"
bus = Gio.bus_get_sync(Gio.BusType.SESSION)


def call(destination, path, interface, method, params):
    return bus.call_sync(
        destination, path, interface, method, params, None,
        Gio.DBusCallFlags.NONE, 2000, None,
    ).unpack()


def watch(registration):
    schema = Gio.DBusNodeInfo.new_for_xml(f"""
      <node><interface name="{WATCHER}">
        <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
        <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
        <property name="ProtocolVersion" type="i" access="read"/>
      </interface></node>
    """)

    def register(_bus, sender, _path, _iface, _method, params, invocation):
        (service,) = params.unpack()
        endpoint = (sender, service) if service.startswith("/") else (service, "/StatusNotifierItem")
        registration.write_text("\n".join(endpoint))
        invocation.return_value(None)

    def get_property(_bus, _sender, _path, _iface, name):
        if name == "IsStatusNotifierHostRegistered":
            return GLib.Variant("b", True)
        return GLib.Variant("i", 0)

    bus.register_object("/StatusNotifierWatcher", schema.interfaces[0], register, get_property, None)
    call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
         "RequestName", GLib.Variant("(su)", (WATCHER, 0)))
    registration.with_suffix(".ready").touch()
    GLib.MainLoop().run()


def click(registration, label):
    destination, path = registration.read_text().splitlines()
    (menu_path,) = call(destination, path, "org.freedesktop.DBus.Properties", "Get",
                        GLib.Variant("(ss)", (ITEM, "Menu")))
    _, (_, _, children) = call(destination, menu_path, MENU, "GetLayout",
                               GLib.Variant("(iias)", (0, 1, ["label"])))
    item_id = next(item for item, props, _ in children if props.get("label") == label)
    call(destination, menu_path, MENU, "Event",
         GLib.Variant("(isvu)", (item_id, "clicked", GLib.Variant("i", 0), 0)))


command, registry, *args = sys.argv[1:]
if command == "watch":
    watch(Path(registry))
elif command == "click":
    click(Path(registry), *args)
else:
    raise SystemExit(f"Unknown command: {command}")
