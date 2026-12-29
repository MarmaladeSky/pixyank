// SPDX-License-Identifier: GPL-3.0-or-later

import Gio from 'gi://Gio';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const api = `<node>
    <interface name="org.gnome.Shell.Extensions.Pixyank">
        <method name="Layout">
            <arg type="(iiii)" direction="out" name="desktop"/>
            <arg type="a(iiii)" direction="out" name="windows"/>
        </method>
    </interface>
</node>`;

export default class PixyankWindows extends Extension {
    #service;

    enable() {
        this.#service = Gio.DBusExportedObject.wrapJSObject(api, this);
        this.#service.export(Gio.DBus.session, '/org/gnome/Shell/Extensions/Pixyank');
    }

    disable() {
        this.#service.unexport();
        this.#service = null;
    }

    Layout() {
        const workspace = global.workspace_manager.get_active_workspace();
        const visible = global.get_window_actors()
            .map(actor => actor.meta_window)
            .filter(win => win.located_on_workspace(workspace) && win.showing_on_its_workspace());
        const frames = global.display.sort_windows_by_stacking(visible).reverse()
            .map(win => {
                const {x, y, width, height} = win.get_frame_rect();
                return [x, y, width, height];
            });
        return [[0, 0, global.stage.width, global.stage.height], frames];
    }
}
