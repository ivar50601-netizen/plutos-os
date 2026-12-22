// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 Plutos OS contributors.
//
// A window's PAP tree as the provider builds it from QAccessibleInterface,
// and the encoder that turns trees into PAP frame bodies: snapshots in parts
// (long values as text deltas inside them), field-level diffs (typing as text
// deltas), invoke results. The rules are the spec's Node table
// and the comments of
// core/pap-schema/proto/pap-v1.proto; pap-tree's diff and pap-schema's
// split_snapshot (core/) are the reference for what a consumer expects.
#ifndef PAP_QT_TREE_H
#define PAP_QT_TREE_H

#include <QAccessible>
#include <QByteArray>
#include <QHash>
#include <QList>
#include <QPointer>
#include <QSet>
#include <QString>
#include <QStringList>

#include <cstdint>
#include <vector>

class QObject;
class QWindow;

namespace pap {

// Node.states bits (pap_schema::states).
enum : quint32 {
    ENABLED = 1u << 0,
    FOCUSED = 1u << 1,
    SELECTED = 1u << 2,
    CHECKED = 1u << 3,
    EXPANDED = 1u << 4,
    BUSY = 1u << 5,
    OFFSCREEN = 1u << 6,
    SECURE = 1u << 7,
    REQUIRED = 1u << 8,
    INVALID = 1u << 9,
    SEE_ONLY = 1u << 11,
};

// Standard verbs (ActionDescriptor.index 1-9) and where app verbs start.
enum : quint32 {
    PRESS = 1,
    FOCUS = 2,
    SET_VALUE = 3,
    SELECT = 4,
    EXPAND = 5,
    COLLAPSE = 6,
    SCROLL_INTO_VIEW = 7,
    SCROLL_BY = 8,
    CONTEXT_MENU = 9,
    FIRST_APP_VERB = 100,
};

// Frame kinds (the header's kind field).
enum : quint16 {
    KIND_SNAPSHOT = 2,
    KIND_DIFF = 3,
    KIND_TEXT_DELTA = 4,
    KIND_INVOKE_RESULT = 6,
};

// Limits from pap-schema: frame body, nodes a part, long values, strings.
constexpr int MAX_PART_BYTES = 64 * 1024;
constexpr int MAX_PART_NODES = 2000;
constexpr int LONG_VALUE_BYTES = 32 * 1024;
constexpr int MAX_STRING_BYTES = 4096;
constexpr int MAX_STRINGS = 65536;
constexpr qint64 MAX_STRING_TABLE_BYTES = 8 * 1024 * 1024;

struct Value {
    enum Kind { None, Text, Number } kind = None;
    QString text;
    double number = 0;
    bool operator==(const Value &o) const
    {
        return kind == o.kind && (kind != Text || text == o.text) && (kind != Number || number == o.number);
    }
    bool operator!=(const Value &o) const { return !(*this == o); }
};

// Caret and selection, in code points. Empty means "no text info".
struct TextInfo {
    bool hasCaret = false;
    quint32 caret = 0;
    bool hasSelection = false;
    quint32 selStart = 0;
    quint32 selEnd = 0;
    bool empty() const { return !hasCaret && !hasSelection; }
    bool operator==(const TextInfo &o) const
    {
        return hasCaret == o.hasCaret && (!hasCaret || caret == o.caret) && hasSelection == o.hasSelection
            && (!hasSelection || (selStart == o.selStart && selEnd == o.selEnd));
    }
    bool operator!=(const TextInfo &o) const { return !(*this == o); }
};

struct Rect {
    qint32 x = 0, y = 0, w = 0, h = 0;
    // All zero is "no bounds", as consumers read it.
    bool none() const { return x == 0 && y == 0 && w == 0 && h == 0; }
    bool operator==(const Rect &o) const { return x == o.x && y == o.y && w == o.w && h == o.h; }
    bool operator!=(const Rect &o) const { return !(*this == o); }
};

struct Node {
    quint64 id = 0;
    QString key;     // "" = none
    int role = 0;    // a PAP Role number; 0 is unknown
    QString roleRaw; // set for unknown roles
    QString name;
    QString description;
    Value value;     // never set on a secure node
    quint32 states = 0;
    Rect bounds;
    QList<quint64> children;
    QList<quint32> actions;
    TextInfo text;   // never set on a secure node
    quint32 rowCount = 0;
    // Provider side only, never sent: the Qt accessible id it came from.
    QAccessible::Id qt = 0;
    bool secure() const { return states & SECURE; }
};

struct Param {
    QString name;
    int kind = 0; // ParamKind: 1 string, 2 number, 3 boolean, 4 one of, 5 file token
    QStringList choices;
    bool operator==(const Param &o) const { return name == o.name && kind == o.kind && choices == o.choices; }
};

// An app verb, as the app declares it (papVerbs) with the index it got.
struct Verb {
    quint32 index = 0;
    QString id;
    QString label;
    QList<Param> params;
    int risk = 0; // Risk: 1 read, 2 change, 3 send, 4 delete, 5 spend
    int undo = 0; // UndoKind: 1 app, 2 files, 3 none
    QString shortcut;
    bool operator==(const Verb &o) const
    {
        return index == o.index && id == o.id && label == o.label && params == o.params && risk == o.risk
            && undo == o.undo && shortcut == o.shortcut;
    }
    bool operator!=(const Verb &o) const { return !(*this == o); }
};

struct Tree {
    quint64 root = 0;
    quint64 focus = 0;
    QHash<quint64, Node> nodes;
    QList<quint64> order;           // pre-order, root first
    QHash<quint64, quint64> parent; // child -> parent
    QList<Verb> verbs;              // by index
    // Where the app's verbs are answered (papInvoke), if it has any.
    QPointer<QObject> verbHandler;
};

// Qt accessible ids to PAP ids, per scene. A PAP id is never given twice:
// a node that leaves the tree and comes back is a new node.
class Ids {
public:
    quint64 idFor(QAccessible::Id qt);
    // Forgets every Qt id not in `seen`.
    void keepOnly(const QSet<QAccessible::Id> &seen);
    QAccessible::Id qtFor(quint64 id) const { return m_toQt.value(id, 0); }

private:
    QHash<QAccessible::Id, quint64> m_toPap;
    QHash<quint64, QAccessible::Id> m_toQt;
    quint64 m_next = 1;
};

// App verbs by id: each id keeps its index for the scene's life, and an
// index is never given to another id.
class VerbIndex {
public:
    quint32 indexFor(const QString &id);

private:
    QHash<QString, quint32> m_index;
    quint32 m_next = FIRST_APP_VERB;
};

// Walks `window`'s accessible tree into a PAP tree.
Tree walk(QWindow *window, Ids &ids, VerbIndex &verbs);

// Whether the walk may not be trusted with a node's text: a password field
// (now or ever), anything under one, or anything the app marks papSecure.
bool everSecure(QAccessible::Id qt);

// Notes which objects of `window` are secure now, hidden ones too, reading
// no text: done when a window gets its scene, so a password field shown as
// plain text later, even before anybody observes the window, stays secure.
// A pass over QObjects: an accessible interface is made only for an object
// that is secure. Returns how many objects it looked at.
int markSecure(QWindow *window);

// For PLUTOS_PAP_QT_MEASURE only: the same through the accessible tree (the
// first version's way, which makes an interface for every node). Returns
// how many nodes it looked at.
int markSecureByAccessibleWalk(QWindow *window);

// The same for one object, as it is shown (Qt sends no event when a line
// edit's echo mode changes, so a password field is noted when it shows).
void markIfSecure(QObject *obj);

// A frame body, encoded, with its kind; `part` for snapshot parts and the
// text deltas inside a part sequence (they wait for room in the ring).
struct Body {
    quint16 kind = 0;
    QByteArray bytes;
    bool part = false;
};

// Per-stream string table and the frame bodies built with it.
class Encoder {
public:
    // The whole tree, in parts; clears the string table first (a snapshot
    // starts the stream's table again).
    std::vector<Body> snapshot(const Tree &t);
    // What changed from `old` to `now`; empty when nothing did.
    std::vector<Body> diff(const Tree &old, const Tree &now);
    static Body invokeResult(quint64 requestId, int status, quint64 resultSeq, const QString &message);
    // The table can take no more strings: the stream must start again with a
    // snapshot.
    bool full() const { return m_full; }

    // Producer side of the string table, public for the encoder's helpers.
    quint32 intern(const QString &s);
    QList<QByteArray> takeNew();

private:
    void clear();
    QHash<QByteArray, quint32> m_index;
    QList<QByteArray> m_new;
    quint32 m_count = 0;
    qint64 m_bytes = 0;
    bool m_full = false;
};

// `s` as UTF-8, cut at a character boundary to at most `max` bytes.
QByteArray utf8Cut(const QString &s, int max);

// The 28-byte header and the body, as one frame.
QByteArray frame(quint16 kind, quint64 seq, quint64 base, const QByteArray &body);

} // namespace pap

#endif
