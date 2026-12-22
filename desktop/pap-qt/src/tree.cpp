// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 Plutos OS contributors.
//
// The walk (QAccessibleInterface -> PAP nodes) and the encoder (trees ->
// frame bodies). See tree.h.
//
// What the walk reads, per node:
// - role: Qt's role mapped to PAP's (AccessKit's names); a role PAP has no
//   name for is ROLE_UNKNOWN with Qt's enum name as the raw role. An object
//   may set the dynamic property papRole to give its own raw role.
// - key: the object's dynamic property papKey, else its objectName (not
//   Qt's own "qt_" names). Never taken from an object another node already
//   stands for (a view's cells share the view's object).
// - name, description, states, bounds (surface coordinates), children in
//   reading order (at most PLUTOS_PAP_QT_MAX_CHILDREN of them; then
//   row_count says how many there are), and the standard verbs the node's
//   QAccessibleActionInterface offers.
// - value and caret, but only of a node that is not secure.
//
// Secure, and so never read for its value, caret or text: a password field
// (Qt's passwordEdit state, or an echoMode other than Normal), a field whose
// inputMethodHints hide its text, an object the app marks papSecure, and
// everything under any of these. A node that was ever secure stays secure
// for its object's life (a password shown as text is still a password).
//
// App verbs: the window's root object (or the QWindow) may hold a dynamic
// property papVerbs, a JSON list of
//   {"id": "mail.send", "label": "Send", "risk": "send", "undo": "none",
//    "shortcut": "Ctrl+Return",
//    "params": [{"name": "to", "kind": "string"},
//               {"name": "format", "kind": "one_of", "choices": ["a", "b"]}]}
// with risk one of read, change, send, delete, spend; undo one of app,
// files, none; param kinds string, number, boolean, one_of, file_token. A
// verb with any other param kind (a path, say) is left out. The same object
// answers them with a slot papInvoke(QString id, QString paramsJson) ->
// QString (bridge.cpp).
#include "tree.h"

#include "pap.pb-c.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QMetaEnum>
#include <QMetaType>
#include <QRegularExpression>
#include <QVariant>
#include <QApplication>
#include <QWidget>
#include <QWindow>

#include <algorithm>
#include <cstring>
#include <deque>
#include <string>

namespace pap {

namespace {

int envInt(const char *name, int dflt, int lo, int hi)
{
    bool ok = false;
    int v = qEnvironmentVariableIntValue(name, &ok);
    return ok && v >= lo && v <= hi ? v : dflt;
}

// Tune values: defaults, overridable by the environment.
int maxChildren()
{
    static const int v = envInt("PLUTOS_PAP_QT_MAX_CHILDREN", 1000, 1, 100000);
    return v;
}

int maxNodes()
{
    static const int v = envInt("PLUTOS_PAP_QT_MAX_NODES", 20000, 1, 1000000);
    return v;
}

constexpr int MAX_DEPTH = 64;

QSet<QAccessible::Id> &secureIds()
{
    static QSet<QAccessible::Id> ids;
    return ids;
}

QString cut(const QString &s)
{
    if (s.size() * 3 <= MAX_STRING_BYTES)
        return s;
    return QString::fromUtf8(utf8Cut(s, MAX_STRING_BYTES));
}

// The code point at UTF-16 offset `u16` of `s`.
quint32 codePointAt(const QString &s, int u16)
{
    quint32 n = 0;
    const int end = std::min<int>(u16, s.size());
    for (int i = 0; i < end; ++i) {
        if (s.at(i).isLowSurrogate() && i > 0 && s.at(i - 1).isHighSurrogate())
            continue;
        ++n;
    }
    return n;
}

int intOf(const QVariant &v, bool *ok)
{
    *ok = false;
    if (!v.isValid())
        return 0;
    int out = 0;
    if (QMetaType::convert(v.metaType(), v.constData(), QMetaType::fromType<int>(), &out)) {
        *ok = true;
        return out;
    }
    return 0;
}

// Whether the object says its text is a secret, whatever its role says.
bool objectSecure(QObject *obj)
{
    if (!obj)
        return false;
    if (obj->property("papSecure").toBool())
        return true;
    bool ok = false;
    // QLineEdit, QQuickTextInput: Normal is 0.
    int echo = intOf(obj->property("echoMode"), &ok);
    if (ok && echo != 0)
        return true;
    // Qt::ImhHiddenText | Qt::ImhSensitiveData.
    int hints = intOf(obj->property("inputMethodHints"), &ok);
    return ok && (hints & (int(Qt::ImhHiddenText) | int(Qt::ImhSensitiveData))) != 0;
}

// PAP role numbers (core/pap-schema/proto/pap-v1.proto, Role; frozen).
enum PapRole : int {
    R_UNKNOWN = 0,
    R_CELL = 2,
    R_LABEL = 3,
    R_IMAGE = 4,
    R_LINK = 5,
    R_ROW = 6,
    R_LIST_ITEM = 7,
    R_TREE_ITEM = 9,
    R_MENU_ITEM = 11,
    R_PARAGRAPH = 13,
    R_GENERIC_CONTAINER = 14,
    R_CHECK_BOX = 15,
    R_RADIO_BUTTON = 16,
    R_TEXT_INPUT = 17,
    R_BUTTON = 18,
    R_PANE = 20,
    R_ROW_HEADER = 21,
    R_COLUMN_HEADER = 22,
    R_LIST = 24,
    R_TABLE = 25,
    R_MENU = 30,
    R_MULTILINE_TEXT_INPUT = 31,
    R_SEARCH_INPUT = 32,
    R_PASSWORD_INPUT = 40,
    R_ALERT = 44,
    R_APPLICATION = 46,
    R_BLOCKQUOTE = 50,
    R_CANVAS = 51,
    R_CARET = 53,
    R_COLOR_WELL = 55,
    R_COMBO_BOX = 56,
    R_EDITABLE_COMBO_BOX = 57,
    R_COMPLEMENTARY = 58,
    R_DIALOG = 66,
    R_DOCUMENT = 68,
    R_FOOTER = 74,
    R_FORM = 75,
    R_GROUP = 78,
    R_HEADING = 80,
    R_MATH = 92,
    R_MENU_BAR = 93,
    R_MENU_ITEM_CHECK_BOX = 94,
    R_NOTE = 99,
    R_PROGRESS_INDICATOR = 101,
    R_SCROLL_BAR = 107,
    R_SECTION = 110,
    R_SLIDER = 113,
    R_SPIN_BUTTON = 114,
    R_SPLITTER = 115,
    R_STATUS = 116,
    R_TAB = 120,
    R_TAB_LIST = 121,
    R_TAB_PANEL = 122,
    R_TIME = 124,
    R_TITLE_BAR = 126,
    R_TOOLBAR = 127,
    R_TOOLTIP = 128,
    R_TREE = 129,
    R_WINDOW = 133,
    R_TERMINAL = 181,
};

bool isTextRole(int r)
{
    return r == R_TEXT_INPUT || r == R_MULTILINE_TEXT_INPUT || r == R_SEARCH_INPUT || r == R_PASSWORD_INPUT
        || r == R_EDITABLE_COMBO_BOX;
}

int papRole(QAccessible::Role r, const QAccessible::State &st, bool secure, QString *raw)
{
    switch (r) {
    case QAccessible::TitleBar: return R_TITLE_BAR;
    case QAccessible::MenuBar: return R_MENU_BAR;
    case QAccessible::ScrollBar: return R_SCROLL_BAR;
    case QAccessible::Caret: return R_CARET;
    case QAccessible::AlertMessage: return R_ALERT;
    case QAccessible::Window: return R_WINDOW;
    case QAccessible::Client: return R_GENERIC_CONTAINER;
    case QAccessible::PopupMenu: return R_MENU;
    case QAccessible::MenuItem: return st.checkable ? R_MENU_ITEM_CHECK_BOX : R_MENU_ITEM;
    case QAccessible::ToolTip: return R_TOOLTIP;
    case QAccessible::Application: return R_APPLICATION;
    case QAccessible::Document: return R_DOCUMENT;
    case QAccessible::Pane: return R_PANE;
    case QAccessible::Dialog: return R_DIALOG;
    case QAccessible::Grouping: return R_GROUP;
    case QAccessible::ToolBar: return R_TOOLBAR;
    case QAccessible::StatusBar: return R_STATUS;
    case QAccessible::Table: return R_TABLE;
    case QAccessible::ColumnHeader: return R_COLUMN_HEADER;
    case QAccessible::RowHeader: return R_ROW_HEADER;
    case QAccessible::Row: return R_ROW;
    case QAccessible::Cell: return R_CELL;
    case QAccessible::Link: return R_LINK;
    case QAccessible::HelpBalloon: return R_TOOLTIP;
    case QAccessible::List: return R_LIST;
    case QAccessible::ListItem: return R_LIST_ITEM;
    case QAccessible::Tree: return R_TREE;
    case QAccessible::TreeItem: return R_TREE_ITEM;
    case QAccessible::PageTab: return R_TAB;
    case QAccessible::PropertyPage: return R_TAB_PANEL;
    case QAccessible::Graphic: return R_IMAGE;
    case QAccessible::StaticText: return R_LABEL;
    case QAccessible::EditableText:
        if (secure)
            return R_PASSWORD_INPUT;
        if (st.searchEdit)
            return R_SEARCH_INPUT;
        return st.multiLine ? R_MULTILINE_TEXT_INPUT : R_TEXT_INPUT;
    case QAccessible::Button:
    case QAccessible::ButtonDropDown:
    case QAccessible::ButtonMenu:
    case QAccessible::ButtonDropGrid: return R_BUTTON;
    case QAccessible::CheckBox: return R_CHECK_BOX;
    case QAccessible::RadioButton: return R_RADIO_BUTTON;
    case QAccessible::ComboBox: return st.editable ? R_EDITABLE_COMBO_BOX : R_COMBO_BOX;
    case QAccessible::ProgressBar: return R_PROGRESS_INDICATOR;
    case QAccessible::Dial:
    case QAccessible::Slider: return R_SLIDER;
    case QAccessible::SpinBox: return R_SPIN_BUTTON;
    case QAccessible::Canvas: return R_CANVAS;
    case QAccessible::Equation: return R_MATH;
    case QAccessible::PageTabList: return R_TAB_LIST;
    case QAccessible::Clock: return R_TIME;
    case QAccessible::Splitter: return R_SPLITTER;
    case QAccessible::LayeredPane: return R_PANE;
    case QAccessible::Terminal: return R_TERMINAL;
    case QAccessible::Paragraph: return R_PARAGRAPH;
    case QAccessible::WebDocument: return R_DOCUMENT;
    case QAccessible::Section: return R_SECTION;
    case QAccessible::Notification: return R_ALERT;
    case QAccessible::ColorChooser: return R_COLOR_WELL;
    case QAccessible::Footer: return R_FOOTER;
    case QAccessible::Form: return R_FORM;
    case QAccessible::Heading: return R_HEADING;
    case QAccessible::Note: return R_NOTE;
    case QAccessible::ComplementaryContent: return R_COMPLEMENTARY;
    case QAccessible::BlockQuote: return R_BLOCKQUOTE;
    default: break;
    }
    const QMetaEnum e = QMetaEnum::fromType<QAccessible::Role>();
    const char *k = e.valueToKey(r);
    *raw = k ? QString::fromLatin1(k) : QStringLiteral("role%1").arg(int(r));
    return secure && r == QAccessible::EditableText ? R_PASSWORD_INPUT : R_UNKNOWN;
}

QString keyOf(QObject *obj)
{
    if (!obj)
        return {};
    const QVariant k = obj->property("papKey");
    if (k.isValid())
        return cut(k.toString());
    const QString on = obj->objectName();
    if (on.isEmpty() || on.startsWith(QLatin1String("qt_")))
        return {};
    return cut(on);
}

int paramKind(const QString &k)
{
    if (k == QLatin1String("string")) return 1;
    if (k == QLatin1String("number")) return 2;
    if (k == QLatin1String("boolean")) return 3;
    if (k == QLatin1String("one_of")) return 4;
    if (k == QLatin1String("file_token")) return 5;
    return 0;
}

int riskOf(const QString &r)
{
    static const char *names[] = {"read", "change", "send", "delete", "spend"};
    for (int i = 0; i < 5; ++i)
        if (r == QLatin1String(names[i]))
            return i + 1;
    return 0;
}

int undoOf(const QString &u)
{
    if (u == QLatin1String("app")) return 1;
    if (u == QLatin1String("files")) return 2;
    if (u == QLatin1String("none")) return 3;
    return 0;
}

// The app verbs `holder` declares in papVerbs.
QList<Verb> readVerbs(QObject *holder, VerbIndex &index)
{
    QList<Verb> out;
    const QVariant prop = holder->property("papVerbs");
    if (!prop.isValid())
        return out;
    const QJsonDocument doc = QJsonDocument::fromJson(prop.toString().toUtf8());
    if (!doc.isArray())
        return out;
    static const QRegularExpression idRe(QStringLiteral("^[a-z][a-z0-9_]*(\\.[a-z0-9_]+)+$"));
    static const QRegularExpression nameRe(QStringLiteral("^[a-z_][a-z0-9_]*$"));
    QSet<QString> ids;
    for (const QJsonValue &v : doc.array()) {
        const QJsonObject o = v.toObject();
        Verb verb;
        verb.id = o.value(QLatin1String("id")).toString();
        if (verb.id.size() > 128 || !idRe.match(verb.id).hasMatch() || ids.contains(verb.id))
            continue;
        verb.label = cut(o.value(QLatin1String("label")).toString(verb.id));
        verb.risk = riskOf(o.value(QLatin1String("risk")).toString());
        verb.undo = undoOf(o.value(QLatin1String("undo")).toString());
        // Send and spend actions never have undo.
        if (verb.risk == 3 || verb.risk == 5)
            verb.undo = 3;
        verb.shortcut = o.value(QLatin1String("shortcut")).toString().left(64);
        bool ok = true;
        for (const QJsonValue &pv : o.value(QLatin1String("params")).toArray()) {
            const QJsonObject po = pv.toObject();
            Param p;
            p.name = po.value(QLatin1String("name")).toString();
            p.kind = paramKind(po.value(QLatin1String("kind")).toString());
            for (const QJsonValue &c : po.value(QLatin1String("choices")).toArray())
                p.choices << cut(c.toString());
            if (p.kind == 0 || !nameRe.match(p.name).hasMatch() || (p.kind == 4 && p.choices.isEmpty())) {
                ok = false;
                break;
            }
            verb.params << p;
        }
        if (!ok)
            continue;
        ids.insert(verb.id);
        verb.index = index.indexFor(verb.id);
        out << verb;
    }
    std::sort(out.begin(), out.end(), [](const Verb &a, const Verb &b) { return a.index < b.index; });
    return out;
}

struct Walker {
    Ids &ids;
    QPoint origin;
    Tree t;
    QSet<QAccessible::Id> seen;

    quint64 visit(QAccessibleInterface *iface, quint64 parentId, QObject *parentObj, bool underSecure,
                  int depth);
};

quint64 Walker::visit(QAccessibleInterface *iface, quint64 parentId, QObject *parentObj, bool underSecure,
                      int depth)
{
    if (!iface || !iface->isValid())
        return 0;
    const QAccessible::State st = iface->state();
    if (st.invisible && parentId != 0)
        return 0;
    const QAccessible::Id qt = QAccessible::uniqueId(iface);
    if (seen.contains(qt) || t.nodes.size() >= maxNodes())
        return 0;
    seen.insert(qt);

    Node n;
    n.id = ids.idFor(qt);
    n.qt = qt;
    QObject *obj = iface->object();
    // A node standing for the same object as its parent (a view's cell)
    // takes nothing of the object's own: no key, no raw role, no secrecy
    // marks beyond what it inherits.
    QObject *own = obj && obj != parentObj ? obj : nullptr;
    const bool secure = underSecure || st.passwordEdit || objectSecure(own) || secureIds().contains(qt);
    if (secure)
        secureIds().insert(qt);

    const QAccessible::Role qrole = iface->role();
    n.role = papRole(qrole, st, secure, &n.roleRaw);
    if (own) {
        const QString raw = own->property("papRole").toString();
        if (!raw.isEmpty()) {
            n.role = R_UNKNOWN;
            n.roleRaw = cut(raw);
        }
    }
    n.key = keyOf(own);
    n.name = cut(iface->text(QAccessible::Name));
    n.description = cut(iface->text(QAccessible::Description));

    quint32 s = 0;
    if (!st.disabled) s |= ENABLED;
    if (st.focused) s |= FOCUSED;
    if (st.selected) s |= SELECTED;
    if (st.checked) s |= CHECKED;
    if (st.expanded) s |= EXPANDED;
    if (st.busy) s |= BUSY;
    if (st.offscreen) s |= OFFSCREEN;
    if (secure) s |= SECURE;
    if (own && own->property("papSeeOnly").toBool()) s |= SEE_ONLY;
    n.states = s;

    const QRect r = iface->rect();
    if (r.isValid())
        n.bounds = Rect{r.x() - origin.x(), r.y() - origin.y(), r.width(), r.height()};

    const bool textRole = isTextRole(n.role) || qrole == QAccessible::EditableText;
    if (!secure) {
        if (textRole) {
            n.value.kind = Value::Text;
            n.value.text = iface->text(QAccessible::Value);
            if (QAccessibleTextInterface *ti = iface->textInterface()) {
                n.text.hasCaret = true;
                n.text.caret = codePointAt(n.value.text, ti->cursorPosition());
                if (ti->selectionCount() > 0) {
                    int a = 0, b = 0;
                    ti->selection(0, &a, &b);
                    if (a != b) {
                        n.text.hasSelection = true;
                        n.text.selStart = codePointAt(n.value.text, std::min(a, b));
                        n.text.selEnd = codePointAt(n.value.text, std::max(a, b));
                    }
                }
            }
        } else if (QAccessibleValueInterface *vi = iface->valueInterface()) {
            bool ok = false;
            const double d = vi->currentValue().toDouble(&ok);
            if (ok) {
                n.value.kind = Value::Number;
                n.value.number = d;
            }
        } else if (qrole == QAccessible::ComboBox) {
            n.value.kind = Value::Text;
            n.value.text = iface->text(QAccessible::Value);
        }
    }

    QStringList names;
    if (QAccessibleActionInterface *ai = iface->actionInterface())
        names = ai->actionNames();
    const auto has = [&](const QString &a) { return names.contains(a); };
    if (has(QAccessibleActionInterface::pressAction()) || has(QAccessibleActionInterface::toggleAction()))
        n.actions << PRESS;
    if (has(QAccessibleActionInterface::setFocusAction()))
        n.actions << FOCUS;
    const bool valueRole = qrole == QAccessible::Slider || qrole == QAccessible::SpinBox
        || qrole == QAccessible::Dial || qrole == QAccessible::ScrollBar;
    if (!secure && !st.readOnly
        && ((textRole && st.editable) || (valueRole && iface->valueInterface())))
        n.actions << SET_VALUE;
    if (st.selectable) {
        QAccessibleInterface *p = iface->parent();
        bool viaParent = false;
#if QT_VERSION >= QT_VERSION_CHECK(6, 5, 0)
        viaParent = p && p->selectionInterface();
#endif
        if (viaParent || has(QAccessibleActionInterface::toggleAction()))
            n.actions << SELECT;
    }
    // Expand or collapse a tree item (as Task 41 offers "expand or
    // contract": one of the two, by its state). Qt has no action for it; the
    // bridge asks the item's tree view.
    if (qrole == QAccessible::TreeItem && st.expandable)
        n.actions << (st.expanded ? COLLAPSE : EXPAND);
    // Scrolling where the node offers Qt's scroll actions (Qt Quick items
    // with Accessible.onScroll*Action; no widget has them).
    if (has(QAccessibleActionInterface::scrollUpAction()) || has(QAccessibleActionInterface::scrollDownAction())
        || has(QAccessibleActionInterface::scrollLeftAction())
        || has(QAccessibleActionInterface::scrollRightAction()))
        n.actions << SCROLL_BY;
    if (has(QAccessibleActionInterface::showMenuAction()))
        n.actions << CONTEXT_MENU;

    if (parentId)
        t.parent.insert(n.id, parentId);
    if (st.focused && !t.focus)
        t.focus = n.id;
    t.order.append(n.id);

    if (depth < MAX_DEPTH) {
        const int count = iface->childCount();
        const int lim = std::min(count, maxChildren());
        for (int i = 0; i < lim; ++i) {
            const quint64 c = visit(iface->child(i), n.id, obj, secure, depth + 1);
            if (c)
                n.children.append(c);
        }
        if (count > lim)
            n.rowCount = quint32(count);
    }
    const quint64 id = n.id;
    t.nodes.insert(id, std::move(n));
    return id;
}

} // namespace

QByteArray utf8Cut(const QString &s, int max)
{
    QByteArray b = s.toUtf8();
    if (b.size() <= max)
        return b;
    int n = max;
    // Back up to the start of the character byte `n` is inside.
    while (n > 0 && (uchar(b.at(n)) & 0xC0) == 0x80)
        --n;
    b.truncate(n);
    return b;
}

QByteArray frame(quint16 kind, quint64 seq, quint64 base, const QByteArray &body)
{
    QByteArray f(28 + body.size(), Qt::Uninitialized);
    auto *p = reinterpret_cast<uchar *>(f.data());
    p[0] = 'P';
    p[1] = 'A';
    p[2] = 'P';
    p[3] = '1';
    const auto le = [&](int at, quint64 v, int bytes) {
        for (int i = 0; i < bytes; ++i)
            p[at + i] = uchar(v >> (8 * i));
    };
    le(4, 1, 2); // schema version 1
    le(6, kind, 2);
    le(8, seq, 8);
    le(16, base, 8);
    le(24, quint64(body.size()), 4);
    memcpy(p + 28, body.constData(), size_t(body.size()));
    return f;
}

quint64 Ids::idFor(QAccessible::Id qt)
{
    auto it = m_toPap.constFind(qt);
    if (it != m_toPap.constEnd())
        return it.value();
    const quint64 id = m_next++;
    m_toPap.insert(qt, id);
    m_toQt.insert(id, qt);
    return id;
}

void Ids::keepOnly(const QSet<QAccessible::Id> &seen)
{
    for (auto it = m_toPap.begin(); it != m_toPap.end();) {
        if (!seen.contains(it.key())) {
            m_toQt.remove(it.value());
            it = m_toPap.erase(it);
        } else {
            ++it;
        }
    }
}

quint32 VerbIndex::indexFor(const QString &id)
{
    auto it = m_index.constFind(id);
    if (it != m_index.constEnd())
        return it.value();
    const quint32 i = m_next++;
    m_index.insert(id, i);
    return i;
}

bool everSecure(QAccessible::Id qt)
{
    return secureIds().contains(qt);
}

namespace {

void scanSecure(QAccessibleInterface *iface, QObject *parentObj, bool under, int depth, int &budget,
                int &seen)
{
    if (!iface || !iface->isValid() || depth > MAX_DEPTH || --budget < 0)
        return;
    ++seen;
    QObject *obj = iface->object();
    QObject *own = obj && obj != parentObj ? obj : nullptr;
    const bool secure = under || iface->state().passwordEdit || objectSecure(own);
    if (secure)
        secureIds().insert(QAccessible::uniqueId(iface));
    const int count = std::min(iface->childCount(), maxChildren());
    for (int i = 0; i < count; ++i)
        scanSecure(iface->child(i), obj, secure, depth + 1, budget, seen);
}

} // namespace

void markIfSecure(QObject *obj)
{
    if (!obj || !objectSecure(obj))
        return;
    if (QAccessibleInterface *i = QAccessible::queryAccessibleInterface(obj))
        secureIds().insert(QAccessible::uniqueId(i));
}

int markSecureByAccessibleWalk(QWindow *window)
{
    int budget = maxNodes();
    int seen = 0;
    if (QAccessibleInterface *root = window ? window->accessibleRoot() : nullptr)
        scanSecure(root, nullptr, false, 0, budget, seen);
    return seen;
}

int markSecure(QWindow *window)
{
    if (!window)
        return 0;
    // The window and, for a widget window, its widget (which is not a
    // QObject child of the QWindow), with every object under them.
    QList<QObject *> roots{window};
    for (QWidget *w : QApplication::topLevelWidgets())
        if (w->windowHandle() == window)
            roots << w;
    int seen = 0;
    for (QObject *root : roots) {
        markIfSecure(root);
        const QList<QObject *> all = root->findChildren<QObject *>();
        for (QObject *o : all)
            markIfSecure(o);
        seen += 1 + int(all.size());
    }
    return seen;
}

Tree walk(QWindow *window, Ids &ids, VerbIndex &verbs)
{
    QAccessibleInterface *root = window ? window->accessibleRoot() : nullptr;
    // Surface coordinates: the window's origin, less the decorations Qt
    // draws itself (client-side), which are part of the surface.
    const QMargins fm = window ? window->frameMargins() : QMargins();
    const QPoint origin = window ? window->mapToGlobal(QPoint(0, 0)) - QPoint(fm.left(), fm.top()) : QPoint();
    Walker w{ids, origin, Tree{}, {}};
    if (root) {
        w.t.root = w.visit(root, 0, nullptr, false, 0);
        QObject *holder = root->object();
        if (!holder || !holder->property("papVerbs").isValid())
            holder = window;
        w.t.verbs = readVerbs(holder, verbs);
        if (!w.t.verbs.isEmpty())
            w.t.verbHandler = holder;
    }
    ids.keepOnly(w.seen);
    // Drop sticky secrecy of objects that are gone, so the set stays small.
    auto &sec = secureIds();
    if (sec.size() > 4096) {
        for (auto it = sec.begin(); it != sec.end();)
            it = QAccessible::accessibleInterface(*it) ? std::next(it) : sec.erase(it);
    }
    return std::move(w.t);
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

void Encoder::clear()
{
    m_index.clear();
    m_new.clear();
    m_count = 0;
    m_bytes = 0;
    m_full = false;
}

quint32 Encoder::intern(const QString &s)
{
    if (s.isEmpty())
        return 0;
    const QByteArray b = utf8Cut(s, MAX_STRING_BYTES);
    auto it = m_index.constFind(b);
    if (it != m_index.constEnd())
        return it.value();
    if (m_count >= quint32(MAX_STRINGS) || m_bytes + b.size() > MAX_STRING_TABLE_BYTES) {
        m_full = true;
        return 0;
    }
    ++m_count;
    m_bytes += b.size();
    m_index.insert(b, m_count);
    m_new.append(b);
    return m_count;
}

QList<QByteArray> Encoder::takeNew()
{
    QList<QByteArray> out;
    out.swap(m_new);
    return out;
}

namespace {

// The bindings come from a proto2 copy of the schema (regen.sh), where every
// singular field has explicit presence. A field the schema leaves implicit
// is set with PB_SET, which sends it only when it is not zero, as proto3
// would; a proto3 `optional` field is set with its has_ flag directly.
#define PB_SET(msg, field, v)                                                                      \
    do {                                                                                           \
        (msg)->field = (v);                                                                        \
        (msg)->has_##field = ((msg)->field != 0);                                                  \
    } while (0)

// Stable storage for one body's protobuf-c structs (deque never moves its
// elements).
struct Arena {
    std::deque<std::string> strs;
    std::deque<std::vector<uint64_t>> u64s;
    std::deque<std::vector<uint32_t>> u32s;
    std::deque<std::vector<char *>> charps;
    std::deque<Plutos__Pap__V1__Node> nodes;
    std::deque<Plutos__Pap__V1__Value> values;
    std::deque<Plutos__Pap__V1__Rect> rects;
    std::deque<Plutos__Pap__V1__IdList> idlists;
    std::deque<Plutos__Pap__V1__U32List> u32lists;
    std::deque<Plutos__Pap__V1__TextInfo> texts;
    std::deque<Plutos__Pap__V1__ActionDescriptor> actions;
    std::deque<Plutos__Pap__V1__ParamSpec> params;
    std::deque<std::vector<Plutos__Pap__V1__ParamSpec *>> paramps;

    char *str(const QByteArray &b)
    {
        strs.emplace_back(b.constData(), size_t(b.size()));
        return &strs.back()[0];
    }
    template <typename T> T *make(std::deque<T> &d, const T &init)
    {
        d.push_back(init);
        return &d.back();
    }
};

size_t varintLen(uint64_t v)
{
    size_t n = 1;
    while (v >= 0x80) {
        v >>= 7;
        ++n;
    }
    return n;
}

// What a length-delimited field of `len` bytes costs in its message.
size_t fieldLen(size_t len)
{
    return 1 + varintLen(len) + len;
}

// Room kept in every part for root, focus, more and the packed list's
// header.
constexpr size_t PART_OVERHEAD = 64;
constexpr size_t DELTA_OVERHEAD = 32;

struct LongValue {
    quint64 node;
    QString text;
};

// Builds protobuf-c nodes with the encoder's string table.
struct Builder {
    Encoder &enc;
    Arena &a;

    Plutos__Pap__V1__Value *value(const Value &v, quint64 node, std::vector<LongValue> *longs)
    {
        Plutos__Pap__V1__Value init = PLUTOS__PAP__V1__VALUE__INIT;
        auto *p = a.make(a.values, init);
        if (v.kind == Value::Text) {
            p->kind_case = PLUTOS__PAP__V1__VALUE__KIND_TEXT;
            const QByteArray b = v.text.toUtf8();
            if (longs && b.size() > LONG_VALUE_BYTES) {
                // Sent empty here; the text follows as text deltas.
                p->text = a.str(QByteArray());
                longs->push_back({node, v.text});
            } else {
                p->text = a.str(b);
            }
        } else if (v.kind == Value::Number) {
            p->kind_case = PLUTOS__PAP__V1__VALUE__KIND_NUMBER;
            p->number = v.number;
        }
        return p;
    }

    Plutos__Pap__V1__Rect *rect(const Rect &r)
    {
        Plutos__Pap__V1__Rect init = PLUTOS__PAP__V1__RECT__INIT;
        auto *p = a.make(a.rects, init);
        PB_SET(p, x, r.x);
        PB_SET(p, y, r.y);
        PB_SET(p, w, std::max(0, r.w));
        PB_SET(p, h, std::max(0, r.h));
        return p;
    }

    Plutos__Pap__V1__IdList *ids(const QList<quint64> &l)
    {
        Plutos__Pap__V1__IdList init = PLUTOS__PAP__V1__ID_LIST__INIT;
        auto *p = a.make(a.idlists, init);
        a.u64s.emplace_back(l.begin(), l.end());
        p->n_ids = a.u64s.back().size();
        p->ids = a.u64s.back().data();
        return p;
    }

    Plutos__Pap__V1__U32List *u32s(const QList<quint32> &l)
    {
        Plutos__Pap__V1__U32List init = PLUTOS__PAP__V1__U32_LIST__INIT;
        auto *p = a.make(a.u32lists, init);
        a.u32s.emplace_back(l.begin(), l.end());
        p->n_values = a.u32s.back().size();
        p->values = a.u32s.back().data();
        return p;
    }

    Plutos__Pap__V1__TextInfo *text(const TextInfo &t)
    {
        Plutos__Pap__V1__TextInfo init = PLUTOS__PAP__V1__TEXT_INFO__INIT;
        auto *p = a.make(a.texts, init);
        if (t.hasCaret) {
            p->has_caret = 1;
            p->caret = t.caret;
        }
        if (t.hasSelection) {
            p->has_selection_start = 1;
            p->selection_start = t.selStart;
            p->has_selection_end = 1;
            p->selection_end = t.selEnd;
        }
        return p;
    }

    Plutos__Pap__V1__Node *newNode(quint64 id)
    {
        Plutos__Pap__V1__Node init = PLUTOS__PAP__V1__NODE__INIT;
        auto *p = a.make(a.nodes, init);
        PB_SET(p, id, id);
        return p;
    }

    // Every field not at its default, as a snapshot (or a new node) sends it.
    Plutos__Pap__V1__Node *full(const Node &n, std::vector<LongValue> *longs)
    {
        auto *p = newNode(n.id);
        if (!n.key.isEmpty()) {
            p->has_key_ref = 1;
            p->key_ref = enc.intern(n.key);
        }
        if (n.role) {
            p->has_role = 1;
            p->role = Plutos__Pap__V1__Role(n.role);
        }
        if (!n.roleRaw.isEmpty()) {
            p->has_role_raw_ref = 1;
            p->role_raw_ref = enc.intern(n.roleRaw);
        }
        if (!n.name.isEmpty()) {
            p->has_name_ref = 1;
            p->name_ref = enc.intern(n.name);
        }
        if (!n.description.isEmpty()) {
            p->has_description_ref = 1;
            p->description_ref = enc.intern(n.description);
        }
        if (n.value.kind != Value::None && !n.secure())
            p->value = value(n.value, n.id, longs);
        if (n.states) {
            p->has_states = 1;
            p->states = n.states;
        }
        if (!n.bounds.none())
            p->bounds = rect(n.bounds);
        if (!n.children.isEmpty())
            p->children = ids(n.children);
        if (!n.actions.isEmpty())
            p->actions = u32s(n.actions);
        if (!n.text.empty() && !n.secure())
            p->text = text(n.text);
        if (n.rowCount) {
            p->has_row_count = 1;
            p->row_count = n.rowCount;
        }
        return p;
    }

    // Only what changed from `o` to `n`; null when nothing did. A text value
    // that changed goes as text deltas into `deltas`, not in the upsert.
    Plutos__Pap__V1__Node *changed(const Node &o, const Node &n, std::vector<Body> &deltas)
    {
        auto *p = newNode(n.id);
        bool any = false;
        if (o.key != n.key) {
            p->has_key_ref = 1;
            p->key_ref = enc.intern(n.key);
            any = true;
        }
        if (o.role != n.role) {
            p->has_role = 1;
            p->role = Plutos__Pap__V1__Role(n.role);
            any = true;
        }
        if (o.roleRaw != n.roleRaw) {
            p->has_role_raw_ref = 1;
            p->role_raw_ref = enc.intern(n.roleRaw);
            any = true;
        }
        if (o.name != n.name) {
            p->has_name_ref = 1;
            p->name_ref = enc.intern(n.name);
            any = true;
        }
        if (o.description != n.description) {
            p->has_description_ref = 1;
            p->description_ref = enc.intern(n.description);
            any = true;
        }
        if (n.secure()) {
            // Never a value; clear one the consumer may still hold.
            if (o.value.kind != Value::None && !o.secure()) {
                p->value = value(Value{}, n.id, nullptr);
                any = true;
            }
        } else if (o.value != n.value) {
            if (o.value.kind == Value::Text && n.value.kind == Value::Text) {
                textDeltas(n.id, o.value.text, n.value.text, deltas);
            } else {
                std::vector<LongValue> longs;
                p->value = value(n.value, n.id, &longs);
                for (const LongValue &l : longs)
                    textDeltas(l.node, QString(), l.text, deltas);
                any = true;
            }
        }
        if (o.states != n.states) {
            p->has_states = 1;
            p->states = n.states;
            any = true;
        }
        if (o.bounds != n.bounds) {
            p->bounds = rect(n.bounds);
            any = true;
        }
        if (o.children != n.children) {
            p->children = ids(n.children);
            any = true;
        }
        if (o.actions != n.actions) {
            p->actions = u32s(n.actions);
            any = true;
        }
        if (n.secure()) {
            if (!o.text.empty() && !o.secure()) {
                p->text = text(TextInfo{});
                any = true;
            }
        } else if (o.text != n.text) {
            p->text = text(n.text);
            any = true;
        }
        if (o.rowCount != n.rowCount) {
            p->has_row_count = 1;
            p->row_count = n.rowCount;
            any = true;
        }
        return any ? p : nullptr;
    }

    Plutos__Pap__V1__ActionDescriptor *action(const Verb &v)
    {
        Plutos__Pap__V1__ActionDescriptor init = PLUTOS__PAP__V1__ACTION_DESCRIPTOR__INIT;
        auto *p = a.make(a.actions, init);
        PB_SET(p, index, v.index);
        p->id = a.str(v.id.toUtf8());
        PB_SET(p, label_ref, enc.intern(v.label));
        PB_SET(p, risk, Plutos__Pap__V1__Risk(v.risk));
        PB_SET(p, undo, Plutos__Pap__V1__UndoKind(v.undo));
        if (!v.shortcut.isEmpty())
            p->shortcut = a.str(v.shortcut.toUtf8());
        a.paramps.emplace_back();
        auto &ps = a.paramps.back();
        for (const Param &pm : v.params) {
            Plutos__Pap__V1__ParamSpec pinit = PLUTOS__PAP__V1__PARAM_SPEC__INIT;
            auto *s = a.make(a.params, pinit);
            s->name = a.str(pm.name.toUtf8());
            PB_SET(s, kind, Plutos__Pap__V1__ParamKind(pm.kind));
            a.charps.emplace_back();
            for (const QString &c : pm.choices)
                a.charps.back().push_back(a.str(c.toUtf8()));
            s->n_choices = a.charps.back().size();
            s->choices = a.charps.back().data();
            ps.push_back(s);
        }
        p->n_params = ps.size();
        p->params = ps.data();
        return p;
    }

    // Text deltas that turn `oldText` into `newText` in node `node`, each at
    // most a part's size, offsets in code points.
    static void textDeltas(quint64 node, const QString &oldText, const QString &newText, std::vector<Body> &out)
    {
        const QList<uint> o = oldText.toUcs4();
        const QList<uint> n = newText.toUcs4();
        qsizetype pre = 0;
        while (pre < o.size() && pre < n.size() && o[pre] == n[pre])
            ++pre;
        qsizetype suf = 0;
        while (suf < o.size() - pre && suf < n.size() - pre && o[o.size() - 1 - suf] == n[n.size() - 1 - suf])
            ++suf;
        quint32 start = quint32(pre);
        quint32 del = quint32(o.size() - pre - suf);
        QString insert = QString::fromUcs4(reinterpret_cast<const char32_t *>(n.constData() + pre),
                                           n.size() - pre - suf);
        const int chunk = MAX_PART_BYTES - int(DELTA_OVERHEAD);
        do {
            const QByteArray piece = utf8Cut(insert, chunk);
            const QString pieceText = QString::fromUtf8(piece);
            Plutos__Pap__V1__TextDelta d = PLUTOS__PAP__V1__TEXT_DELTA__INIT;
            PB_SET(&d, node, node);
            PB_SET(&d, start, start);
            PB_SET(&d, delete_len, del);
            std::string s(piece.constData(), size_t(piece.size()));
            d.insert = &s[0];
            QByteArray b(int(plutos__pap__v1__text_delta__get_packed_size(&d)), Qt::Uninitialized);
            plutos__pap__v1__text_delta__pack(&d, reinterpret_cast<uint8_t *>(b.data()));
            out.push_back(Body{KIND_TEXT_DELTA, b, false});
            start += quint32(pieceText.toUcs4().size());
            del = 0;
            insert = insert.mid(pieceText.size());
        } while (!insert.isEmpty());
    }
};

// One frame body being filled (a snapshot part or a diff frame), cut when
// the next item would not fit.
struct Frames {
    bool snapshot;
    quint64 root;
    std::vector<Body> &out;
    bool oversize = false;

    std::vector<Plutos__Pap__V1__Node *> nodes;
    std::vector<char *> strings;
    std::vector<Plutos__Pap__V1__ActionDescriptor *> actions;
    std::vector<uint64_t> removed;
    std::deque<std::string> stringStore;
    size_t cost = PART_OVERHEAD;
    size_t items = 0;

    // Closes the current frame (more = true) when an item of `len` bytes (a
    // node when `node`) would not fit in it.
    void fit(size_t len, bool node)
    {
        const bool full = cost + len > size_t(MAX_PART_BYTES) || (node && nodes.size() >= size_t(MAX_PART_NODES));
        if (full && items > 0)
            close(true, false, 0);
    }

    // The strings an item uses first, then the item, in one frame.
    void strs(const QList<QByteArray> &news)
    {
        for (const QByteArray &s : news) {
            cost += fieldLen(size_t(s.size()));
            ++items;
            stringStore.emplace_back(s.constData(), size_t(s.size()));
            strings.push_back(&stringStore.back()[0]);
        }
    }

    static size_t strsLen(const QList<QByteArray> &news)
    {
        size_t len = 0;
        for (const QByteArray &s : news)
            len += fieldLen(size_t(s.size()));
        return len;
    }

    void node(Plutos__Pap__V1__Node *p, const QList<QByteArray> &news)
    {
        const size_t len = fieldLen(plutos__pap__v1__node__get_packed_size(p));
        fit(len + strsLen(news), true);
        strs(news);
        cost += len;
        ++items;
        nodes.push_back(p);
    }

    void action(Plutos__Pap__V1__ActionDescriptor *p, const QList<QByteArray> &news)
    {
        const size_t len = fieldLen(plutos__pap__v1__action_descriptor__get_packed_size(p));
        fit(len + strsLen(news), false);
        strs(news);
        cost += len;
        ++items;
        actions.push_back(p);
    }

    void remove(quint64 id)
    {
        const size_t len = varintLen(id);
        fit(len, false);
        cost += len;
        ++items;
        removed.push_back(id);
    }

    void close(bool more, bool hasFocus, quint64 focus)
    {
        QByteArray b;
        if (snapshot) {
            Plutos__Pap__V1__Snapshot s = PLUTOS__PAP__V1__SNAPSHOT__INIT;
            PB_SET(&s, root, root);
            s.n_nodes = nodes.size();
            s.nodes = nodes.data();
            s.n_new_strings = strings.size();
            s.new_strings = strings.data();
            s.n_actions = actions.size();
            s.actions = actions.data();
            PB_SET(&s, more, more);
            if (hasFocus) {
                s.has_focus = 1;
                s.focus = focus;
            }
            b.resize(int(plutos__pap__v1__snapshot__get_packed_size(&s)));
            plutos__pap__v1__snapshot__pack(&s, reinterpret_cast<uint8_t *>(b.data()));
        } else {
            Plutos__Pap__V1__Diff d = PLUTOS__PAP__V1__DIFF__INIT;
            d.n_upserts = nodes.size();
            d.upserts = nodes.data();
            d.n_removed = removed.size();
            d.removed = removed.data();
            d.n_new_strings = strings.size();
            d.new_strings = strings.data();
            d.n_actions = actions.size();
            d.actions = actions.data();
            PB_SET(&d, more, more);
            if (hasFocus) {
                d.has_focus = 1;
                d.focus = focus;
            }
            b.resize(int(plutos__pap__v1__diff__get_packed_size(&d)));
            plutos__pap__v1__diff__pack(&d, reinterpret_cast<uint8_t *>(b.data()));
        }
        if (b.size() > MAX_PART_BYTES)
            oversize = true;
        out.push_back(Body{snapshot ? KIND_SNAPSHOT : KIND_DIFF, b, snapshot});
        nodes.clear();
        strings.clear();
        actions.clear();
        removed.clear();
        stringStore.clear();
        cost = PART_OVERHEAD;
        items = 0;
    }
};

} // namespace

std::vector<Body> Encoder::snapshot(const Tree &t)
{
    clear();
    std::vector<Body> out;
    Arena a;
    Builder b{*this, a};
    Frames f{true, t.root, out};
    std::vector<LongValue> longs;
    for (quint64 id : t.order) {
        auto *p = b.full(t.nodes.value(id), &longs);
        f.node(p, takeNew());
    }
    for (const Verb &v : t.verbs) {
        auto *p = b.action(v);
        f.action(p, takeNew());
    }
    if (!longs.empty()) {
        f.close(true, false, 0);
        for (const LongValue &l : longs) {
            std::vector<Body> ds;
            Builder::textDeltas(l.node, QString(), l.text, ds);
            for (Body &d : ds) {
                d.part = true;
                out.push_back(std::move(d));
            }
        }
    }
    f.close(false, t.focus != 0, t.focus);
    if (f.oversize)
        m_full = true;
    return out;
}

std::vector<Body> Encoder::diff(const Tree &old, const Tree &now)
{
    std::vector<Body> out;
    std::vector<Body> deltas;
    Arena a;
    Builder b{*this, a};
    Frames f{false, now.root, out};
    bool any = false;

    const auto addNode = [&](Plutos__Pap__V1__Node *p) {
        f.node(p, takeNew());
        any = true;
    };

    for (quint64 id : now.order) {
        const Node &n = now.nodes[id];
        auto it = old.nodes.constFind(id);
        if (it == old.nodes.constEnd()) {
            std::vector<LongValue> longs;
            addNode(b.full(n, &longs));
            for (const LongValue &l : longs)
                Builder::textDeltas(l.node, QString(), l.text, deltas);
        } else if (auto *p = b.changed(it.value(), n, deltas)) {
            addNode(p);
        }
    }
    for (const Verb &v : now.verbs) {
        const auto same = std::find_if(old.verbs.begin(), old.verbs.end(),
                                       [&](const Verb &o) { return o.index == v.index; });
        if (same != old.verbs.end() && *same == v)
            continue;
        auto *p = b.action(v);
        f.action(p, takeNew());
        any = true;
    }
    // A removed node's subtree goes with it: name only the topmost.
    for (quint64 id : old.order) {
        if (now.nodes.contains(id))
            continue;
        const quint64 parent = old.parent.value(id, 0);
        if (parent && !now.nodes.contains(parent))
            continue;
        f.remove(id);
        any = true;
    }
    const bool focusMoved = old.focus != now.focus;
    if (any || focusMoved)
        f.close(false, focusMoved, now.focus);
    for (Body &d : deltas)
        out.push_back(std::move(d));
    if (f.oversize)
        m_full = true;
    return out;
}

Body Encoder::invokeResult(quint64 requestId, int status, quint64 resultSeq, const QString &message)
{
    Plutos__Pap__V1__InvokeResult r = PLUTOS__PAP__V1__INVOKE_RESULT__INIT;
    PB_SET(&r, request_id, requestId);
    PB_SET(&r, status, Plutos__Pap__V1__InvokeStatus(status));
    PB_SET(&r, result_seq, resultSeq);
    const QByteArray msg = utf8Cut(message, 1024);
    std::string m(msg.constData(), size_t(msg.size()));
    if (!message.isEmpty())
        r.message = &m[0];
    QByteArray b(int(plutos__pap__v1__invoke_result__get_packed_size(&r)), Qt::Uninitialized);
    plutos__pap__v1__invoke_result__pack(&r, reinterpret_cast<uint8_t *>(b.data()));
    return Body{KIND_INVOKE_RESULT, b, false};
}

} // namespace pap
