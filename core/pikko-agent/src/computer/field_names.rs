//! Fields for a code or a card detail, and pages that ask the person to
//! sign in, in the languages Plutos ships, besides `rules`' English words.
//! A field is known by its role first: a password role in any of the role
//! words elements come with. By name, the helper's lists for web pages
//! (`pap_tree::names_secret`, `names_card_field`) and the card words below
//! are matched in a field only, so a button or a list item named like one
//! is judged as before.

use std::sync::LazyLock;

use regex::Regex;

/// Role words, as elements give them (macOS, AT-SPI and PAP's
/// `role_name`), of a password field.
const PASSWORD_ROLES: &[&str] = &["axsecuretextfield", "password text", "password field"];

/// Role words of a field a person types into or picks a value in. An
/// element with no role word at all counts too.
const FIELD_ROLES: &[&str] = &[
    // macOS (and AT-SPI's, as the Linux helper words them)
    "axtextfield",
    "axtextarea",
    "axsearchfield",
    "axcombobox",
    "axincrementor",
    "axsecuretextfield",
    // AT-SPI
    "text",
    "entry",
    "password text",
    "editbar",
    "autocomplete",
    "spin button",
    // PAP (`pap_tree::role_name`)
    "text field",
    "text area",
    "search field",
    "email field",
    "number field",
    "password field",
    "phone number field",
    "web address field",
    "date field",
    "date and time field",
    "week field",
    "month field",
    "time field",
    "combo box",
    "editable combo box",
];

/// Names of card and bank fields in other languages than English (the
/// English ones are `pap_tree::CARD_WORDS`): the card's number and its
/// security code, a card by kind, and an account's number.
const CARD_NAMES: &[&str] = &[
    // German, Dutch
    r"karten-?\s?nummer",
    r"kreditkarte",
    r"pr[üu]f(nummer|ziffer|code)",
    r"kontonummer",
    r"kaartnummer",
    r"beveiligingscode",
    r"rekeningnummer",
    // French
    r"num[ée]ro\s+de\s+(la\s+)?carte",
    r"carte\s+(bancaire|de\s+cr[ée]dit|de\s+d[ée]bit)",
    r"cryptogramme",
    r"code\s+de\s+s[ée]curit[ée]",
    r"num[ée]ro\s+de\s+compte",
    // Spanish, Portuguese
    r"n[úu]mero\s+de\s+(la\s+)?tarjeta",
    r"tarjeta\s+de\s+(cr[ée]dito|d[ée]bito)",
    r"c[óo]digo\s+de\s+seguridad",
    r"n[úu]mero\s+de\s+cuenta",
    r"n[úu]mero\s+do\s+cart[ãa]o",
    r"cart[ãa]o\s+de\s+(cr[ée]dito|d[ée]bito)",
    r"c[óo]digo\s+de\s+seguran[çc]a",
    r"n[úu]mero\s+da\s+conta",
    // Italian
    r"numero\s+(della\s+|di\s+)?carta",
    r"carta\s+di\s+(credito|debito)",
    r"codice\s+di\s+sicurezza",
    r"numero\s+(di\s+|del\s+)conto",
    // Polish, Czech
    r"numer\s+karty",
    r"karta\s+(kredytowa|debetowa)",
    r"kod\s+bezpiecze[ńn]stwa",
    r"numer\s+(konta|rachunku)",
    r"[čc][íi]slo\s+karty",
    r"bezpe[čc]nostn[íi]\s+k[óo]d",
    r"[čc][íi]slo\s+[úu][čc]tu",
    // Turkish
    r"kart\s+numaras[ıi]",
    r"kredi\s+kart[ıi]",
    r"g[üu]venlik\s+kodu",
    r"hesap\s+numaras[ıi]",
    // Indonesian, Malay, Vietnamese
    r"nomor\s+kartu",
    r"nombor\s+kad",
    r"kode\s+keamanan",
    r"nomor\s+rekening",
    r"số\s+thẻ",
    r"mã\s+bảo\s+mật",
    r"số\s+tài\s+khoản",
    // Russian, Ukrainian
    r"номер\s+карт",
    r"код\s+безопасности",
    r"номер\s+сч[её]та",
    r"номер\s+рахунку",
    // Arabic, Persian, Hindi, Thai
    r"رقم\s*البطاقة",
    r"رمز\s*الأمان",
    r"رقم\s*الحساب",
    r"شماره\s*کارت",
    r"कार्ड\s*(नंबर|संख्या)",
    r"หมายเลขบัตร",
    // Chinese, Japanese, Korean
    r"卡号",
    r"卡號",
    r"信用卡",
    r"安全码",
    r"安全碼",
    r"银行账号",
    r"銀行帳號",
    r"カード番号",
    r"セキュリティ\s*コード",
    r"口座番号",
    r"카드\s*번호",
    r"보안\s*코드",
    r"계좌\s*번호",
];

/// Window titles that ask the person to sign in or prove who they are, in
/// other languages than English, as whole words: German, Dutch, French,
/// Spanish, Portuguese, Italian, Polish, Czech, Turkish, Vietnamese,
/// Malay, Russian and Ukrainian.
const SIGN_IN_WORDS: &[&str] = &[
    "anmelden",
    "einloggen",
    r"zwei-?faktor",
    "inloggen",
    "aanmelden",
    "se connecter",
    "connectez-vous",
    "identifiez-vous",
    r"(double|deux)\s+(authentification|facteurs)",
    r"inicia(r)?\s+sesi[óo]n",
    r"iniciar\s+sess[ãa]o",
    "fazer login",
    r"verificaci[óo]n\s+en\s+dos\s+pasos",
    r"verifica[çc][ãa]o\s+em\s+duas\s+etapas",
    "accedi",
    r"verifica\s+in\s+due\s+passaggi",
    "zaloguj",
    "logowanie",
    "přihlásit",
    "přihlášení",
    r"giriş\s+yap",
    r"oturum\s+aç",
    "đăng nhập",
    "log masuk",
    "войти",
    r"вход\s+в\s+(систему|аккаунт|учётную|учетную)",
    "авторизация",
    "увійти",
];

/// The same in scripts written without spaces between words, or where a
/// word's edge can't be told: Arabic, Persian, Hindi, Thai, Chinese,
/// Japanese and Korean. Found anywhere in a title.
const SIGN_IN_PHRASES: &[&str] = &[
    "تسجيل الدخول",
    "ورود به حساب",
    "साइन इन",
    "लॉग इन",
    "เข้าสู่ระบบ",
    "登录",
    "登入",
    "登錄",
    "ログイン",
    "サインイン",
    "로그인",
];

struct Patterns {
    card: Regex,
    sign_in: Regex,
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| Patterns {
    card: Regex::new(&format!("(?i){}", CARD_NAMES.join("|"))).expect("fixed pattern"),
    sign_in: Regex::new(&format!(
        r"(?i)\b(?:{})\b|{}",
        SIGN_IN_WORDS.join("|"),
        SIGN_IN_PHRASES.join("|")
    ))
    .expect("fixed pattern"),
});

/// `text` in each of its readings (NFKC, invisible characters dealt with),
/// in small letters.
fn folded(text: &str) -> Vec<String> {
    pap_tree::readings(text)
        .into_iter()
        .map(|t| t.to_lowercase())
        .collect()
}

/// Whether `role` is a password field's.
pub fn password_role(role: &str) -> bool {
    PASSWORD_ROLES.contains(&role.trim().to_lowercase().as_str())
}

/// Whether `role` is a field's a person types into or picks a value in (or
/// is no role word at all).
pub fn field_role(role: &str) -> bool {
    let r = role.trim().to_lowercase();
    r.is_empty() || FIELD_ROLES.contains(&r.as_str())
}

/// Whether `name` names a code or a card or bank detail, in any language
/// Plutos ships: the helper's secret and card words, or [`CARD_NAMES`].
pub fn names_code_or_card(name: &str) -> bool {
    pap_tree::names_secret(name)
        || pap_tree::names_card_field(name)
        || folded(name).iter().any(|t| PATTERNS.card.is_match(t))
}

/// Whether a field's app-given key (`card_number`, `otp`) names one, as a
/// web page's `autocomplete` or id would.
pub fn key_names_code_or_card(key: &str) -> bool {
    pap_tree::card_autocomplete(key) || names_code_or_card(key)
}

/// Whether a window titled `title` asks to sign in or prove who you are,
/// in another language than English.
pub fn sign_in_title(title: &str) -> bool {
    folded(title).iter().any(|t| PATTERNS.sign_in.is_match(t))
}
