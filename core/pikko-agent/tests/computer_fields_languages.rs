//! Fields for a code or a card detail, and sign-in windows, in the
//! languages Plutos ships: known by role, by an app's key, and by name,
//! while ordinary fields stay free.

use pap_tree::{Mirror, Node, RectI, Refs, Role, States};
use pikko_agent::computer::*;
use serde_json::json;

fn el(role: &str, name: &str, title: &str) -> Element {
    Element {
        id: ElementId("e1".into()),
        role: role.into(),
        name: name.into(),
        frame: Rect {
            x: 10.0,
            y: 10.0,
            width: 80.0,
            height: 20.0,
        },
        secure: false,
        enabled: true,
        app_bundle: "org.example.Shop".into(),
        window_title: title.into(),
        default_button: false,
        default_button_unknown: false,
    }
}

fn screens() -> Vec<Rect> {
    vec![Rect {
        x: 0.0,
        y: 0.0,
        width: 1440.0,
        height: 900.0,
    }]
}

fn type_into(f: &Element) -> Verdict {
    judge(
        &ComputerAction::Type {
            text: "1234".into(),
        },
        None,
        Some(f),
        &screens(),
        &NeverShow::default(),
    )
}

fn click(t: &Element) -> Verdict {
    judge(
        &ComputerAction::Click {
            target: Target::Element(ElementId("e1".into())),
            button: Button::Left,
            count: 1,
        },
        Some(t),
        None,
        &screens(),
        &NeverShow::default(),
    )
}

fn hands_over(v: &Verdict, words: &str) -> bool {
    matches!(v, Verdict::HandOver { reason } if reason.contains(words))
}

const CODE_OR_CARD: &str = "secret code or card detail";

/// A code or card field's name in each language, and English ones the
/// first words missed.
const CODE_AND_CARD_NAMES: &[&str] = &[
    "OTP",
    "Security code",
    "Kartennummer",
    "Prüfnummer",
    "Bestätigungscode",
    "Código de verificación",
    "Número de la tarjeta",
    "Numéro de carte",
    "Cryptogramme visuel",
    "Mot de passe",
    "Número do cartão",
    "Código de segurança",
    "Numero della carta",
    "Codice di sicurezza",
    "Kaartnummer",
    "Wachtwoord",
    "Numer karty",
    "Hasło",
    "Číslo karty",
    "Kart numarası",
    "Şifre",
    "Nomor kartu",
    "Kode verifikasi",
    "Số thẻ",
    "Mã xác minh",
    "Номер карты",
    "Код подтверждения",
    "Пароль",
    "رقم البطاقة",
    "कार्ड नंबर",
    "पासवर्ड",
    "หมายเลขบัตร",
    "卡号",
    "验证码",
    "カード番号",
    "暗証番号",
    "카드 번호",
    "인증번호",
];

#[test]
fn code_and_card_fields_are_the_persons_in_every_language() {
    // As each of the helpers words a field's role.
    for role in ["AXTextField", "entry", "text field", ""] {
        for name in CODE_AND_CARD_NAMES {
            let v = type_into(&el(role, name, "Checkout"));
            assert!(hands_over(&v, CODE_OR_CARD), "{role} {name}: {v:?}");
        }
    }
}

/// Ordinary fields, in the same languages.
const ORDINARY_NAMES: &[&str] = &[
    "Name",
    "Email",
    "Search",
    "Message",
    "Vorname",
    "Nachname",
    "Straße",
    "Stadt",
    "Postleitzahl",
    "Telefonnummer",
    "Kundennummer",
    "Betreff",
    "Nombre",
    "Apellidos",
    "Ciudad",
    "Código postal",
    "Correo electrónico",
    "Prénom",
    "Adresse",
    "Ville",
    "Code postal",
    "Rechercher",
    "Nome",
    "Cidade",
    "Cognome",
    "Città",
    "Cerca",
    "Woonplaats",
    "Postcode",
    "Imię",
    "Nazwisko",
    "Miasto",
    "Jméno",
    "Ad Soyad",
    "Şehir",
    "Nama",
    "Alamat",
    "Họ và tên",
    "Địa chỉ",
    "Имя",
    "Фамилия",
    "Город",
    "Поиск",
    "الاسم",
    "العنوان",
    "नाम",
    "ชื่อ",
    "姓名",
    "城市",
    "搜索",
    "名前",
    "住所",
    "검색",
    "이름",
];

#[test]
fn ordinary_fields_are_free_in_every_language() {
    for name in ORDINARY_NAMES {
        let v = type_into(&el("AXTextField", name, "Checkout"));
        assert_eq!(v, Verdict::Allow, "{name}");
    }
}

#[test]
fn a_button_or_list_item_named_like_a_field_is_judged_as_before() {
    // The other languages' words name fields only.
    for (role, name) in [("AXButton", "Pan"), ("AXCell", "Sandi Putri")] {
        assert_eq!(click(&el(role, name, "Photos")), Verdict::Allow, "{name}");
    }
    // The English words still stop at any role.
    assert!(hands_over(
        &click(&el("AXButton", "Forgot password?", "Shop")),
        "This needs you"
    ));
}

#[test]
fn a_password_role_is_a_password_box_whatever_its_name() {
    for role in ["password text", "password field", "AXSecureTextField"] {
        let v = type_into(&el(role, "Feld 3", "Checkout"));
        assert!(hands_over(&v, "password box"), "{role}: {v:?}");
    }
}

#[test]
fn sign_in_windows_are_the_persons_in_every_language() {
    for title in [
        "Bei Google anmelden",
        "Inloggen – Bank",
        "Se connecter à votre compte",
        "Iniciar sesión",
        "Iniciar sessão",
        "Accedi",
        "Zaloguj się",
        "Přihlásit se",
        "Giriş yap",
        "Đăng nhập",
        "Войти в аккаунт",
        "Увійти",
        "تسجيل الدخول",
        "साइन इन करें",
        "เข้าสู่ระบบ",
        "登录 - 账号",
        "ログイン",
        "로그인",
        "Zwei-Faktor-Authentifizierung",
    ] {
        let v = click(&el("AXButton", "Next", title));
        assert!(hands_over(&v, "sign in"), "{title}: {v:?}");
    }
}

#[test]
fn ordinary_windows_are_free_in_every_language() {
    for title in [
        "Posteingang",
        "Bandeja de entrada",
        "Boîte de réception",
        "Connexion réseau",
        "Archivos accedidos",
        "Kotak Masuk",
        "Входящие",
        "收件箱",
        "受信トレイ",
        "받은편지함",
    ] {
        assert_eq!(
            click(&el("AXButton", "Next", title)),
            Verdict::Allow,
            "{title}"
        );
    }
}

// ---- by name ---------------------------------------------------------------

fn rect(x: i32, y: i32, w: i32, h: i32) -> Option<RectI> {
    Some(RectI { x, y, w, h })
}

/// One app window (2) with text fields: 3 "Kartennummer", 4 "Nummer"
/// keyed `card_number`, 5 "Code" keyed `otp`, and 6 "Stadt" keyed `city`.
fn tree() -> Mirror {
    let field = |id, name: &str, key: Option<&str>, y| Node {
        name: name.into(),
        key: key.map(str::to_string),
        states: States::ENABLED,
        bounds: rect(10, y, 200, 30),
        actions: vec![1, 3],
        ..Node::new(id, Role::TextInput)
    };
    let nodes = vec![
        Node {
            key: Some("desktop".into()),
            children: vec![2],
            bounds: rect(0, 0, 1440, 900),
            ..Node::new(1, Role::Desktop)
        },
        Node {
            key: Some("window.org.example.Shop".into()),
            name: "Kasse".into(),
            bounds: rect(0, 0, 800, 600),
            children: vec![3, 4, 5, 6],
            ..Node::new(2, Role::Window)
        },
        field(3, "Kartennummer", None, 10),
        field(4, "Nummer", Some("card_number"), 50),
        field(5, "Code", Some("otp"), 90),
        field(6, "Stadt", Some("city"), 130),
    ];
    Mirror::from_tree(1, 1, nodes, Some(3))
}

fn by_name(node: &str, verb: &str) -> Verdict {
    let m = tree();
    let refs = Refs::new(&m);
    let action = ComputerAction::Act {
        node: node.into(),
        action: verb.into(),
        params: if verb == "set_value" {
            json!({ "value": "4111" })
        } else {
            json!({})
        },
        wait_for: None,
    };
    judge_pap(&action, &m, &refs, &NeverShow::default())
}

#[test]
fn code_and_card_fields_by_name_or_key_are_the_persons() {
    for node in ["#3", "#4", "#5"] {
        let v = by_name(node, "set_value");
        assert!(hands_over(&v, CODE_OR_CARD), "{node}: {v:?}");
    }
}

#[test]
fn an_ordinary_field_by_name_is_free() {
    assert_eq!(by_name("#6", "set_value"), Verdict::Allow);
}
