// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 Plutos OS contributors.
//
// pap-qt: a Qt 6 accessibility bridge plugin (key "pap") that publishes a Qt
// app's windows over the Plutos Agent Protocol (PAP). Qt loads it from
// <plugin path>/accessiblebridge/ when the app enters its event loop; it then
// works only on Wayland, and only where the compositor offers
// plutos_agent_provider_v1 (bridge.cpp).
#include "bridge.h"

#include <QtGui/qaccessiblebridge.h>

class PapBridgePlugin : public QAccessibleBridgePlugin {
    Q_OBJECT
    Q_PLUGIN_METADATA(IID QAccessibleBridgeFactoryInterface_iid FILE "pap.json")

public:
    QAccessibleBridge *create(const QString &key) override
    {
        if (key == QLatin1String("pap"))
            return new pap::Bridge();
        return nullptr;
    }
};

#include "plugin.moc"
