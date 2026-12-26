use pikko_apps_core::contacts::{Address, Contact, Labeled, Name};
use pikko_apps_core::vcard::{MAX_CARDS, read, write};
use std::path::Path;

fn sample(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/contacts")
            .join(name),
    )
    .unwrap()
}

fn people(name: &str) -> Vec<Contact> {
    let r = read(&sample(name), 100);
    assert_eq!(r.skipped, 0, "{name}");
    r.people
}

fn kinds(k: &[&str]) -> Vec<String> {
    k.iter().map(|s| s.to_string()).collect()
}

fn values(l: &[Labeled]) -> Vec<&str> {
    l.iter().map(|l| l.value.as_str()).collect()
}

/// Ids and times are new on every read, so compare the rest.
fn same_person(a: &Contact, b: &Contact) -> bool {
    Contact {
        id: a.id,
        created: a.created,
        updated: a.updated,
        ..b.clone()
    } == *a
}

#[test]
fn android_2_1_quoted_printable_names_and_bare_types() {
    let p = people("android-2.1.vcf");
    assert_eq!(p.len(), 2);
    let jose = &p[0];
    // Quoted-printable UTF-8, with a soft line break in the middle of a character's bytes.
    assert_eq!(jose.display, "José Álvarez Martínez");
    assert_eq!(jose.name.family, "Álvarez");
    assert_eq!(jose.name.given, "José");
    assert_eq!(values(&jose.phones), ["+1 555-0101", "(555) 0102"]);
    assert_eq!(jose.phones[0].kinds, kinds(&["cell"]));
    assert_eq!(
        jose.phones[1].kinds,
        kinds(&["home"]),
        "`voice` says nothing"
    );
    assert_eq!(jose.emails[0].kinds, kinds(&["home"]));
    assert_eq!(jose.note, "Met at the market.\nLikes tea.");
    // The photo's indented lines and the blank line after it.
    let photo = jose.extras.iter().find(|x| x.name == "PHOTO").unwrap();
    assert_eq!(photo.value.len(), 160, "{}", photo.value);
    assert!(!photo.value.contains(' '));
    let custom = jose
        .extras
        .iter()
        .find(|x| x.name == "X-ANDROID-CUSTOM")
        .unwrap();
    assert!(
        custom
            .value
            .starts_with("vnd.android.cursor.item/nickname;Pepe;")
    );
    assert!(
        custom.params.is_empty(),
        "decoded, so no ENCODING or CHARSET"
    );
    assert_eq!(p[1].display, "Chidi Okafor");
    assert_eq!(p[1].phones[0].kinds, kinds(&["work", "pref"]));
}

#[test]
fn iphone_3_0_groups_escapes_and_folding() {
    let p = people("iphone-3.0.vcf");
    assert_eq!(p.len(), 1);
    let a = &p[0];
    assert_eq!(
        a.name,
        Name {
            family: "Lindqvist".into(),
            given: "Astrid".into(),
            additional: "Maria".into(),
            prefix: "Dr.".into(),
            suffix: String::new(),
        }
    );
    assert_eq!(a.org, ["Example Widgets, Inc.", "Research"]);
    assert_eq!(a.title, "Head of research");
    assert_eq!(
        values(&a.emails),
        ["Astrid.L@Example.org", "astrid@example.com"]
    );
    assert_eq!(a.emails[0].kinds, kinds(&["pref"]));
    assert_eq!(a.phones[0].kinds, kinds(&["cell", "pref"]));
    assert_eq!(
        a.addresses,
        [Address {
            street: "12 Example Street\nFlat 3".into(),
            locality: "Springfield".into(),
            postal_code: "12345".into(),
            country: "Exampleland".into(),
            kinds: kinds(&["home", "pref"]),
            group: Some("item2".into()),
            ..Address::default()
        }]
    );
    assert_eq!(
        a.note,
        "Allergic to peanuts; bring snacks, not nuts.\nCall after 6pm on weekdays."
    );
    assert_eq!(a.birthday, "1985-03-14");
    assert_eq!(a.urls[0].value, "https://example.org/astrid?a=1,2");
    // The label belongs to the email: both keep their group.
    let label = a.extras.iter().find(|x| x.name == "X-ABLABEL").unwrap();
    assert_eq!(label.group.as_deref(), Some("item1"));
    assert_eq!(a.emails[0].group.as_deref(), Some("item1"));
    assert_eq!(a.emails[1].group, None);
    assert!(a.extras.iter().all(|x| x.name != "PRODID"));
}

#[test]
fn v4_links_pref_and_quoted_params() {
    let p = people("v4.vcf");
    let m = &p[0];
    assert_eq!(m.display, "Mei Chen");
    assert_eq!(values(&m.phones), ["+1-555-0105", "+1-555-0106;ext=12"]);
    assert_eq!(m.phones[0].kinds, kinds(&["cell", "text", "pref"]));
    // The `:` inside the quoted LABEL doesn't end the name: the value is all the address.
    assert_eq!(
        m.addresses,
        [Address {
            extended: "Suite 4".into(),
            street: "1 Main St.".into(),
            locality: "Townsville".into(),
            region: "TS".into(),
            postal_code: "99999".into(),
            country: "Exampleland".into(),
            kinds: kinds(&["work"]),
            ..Address::default()
        }]
    );
    assert_eq!(m.birthday, "--0412");
    let uid = m.extras.iter().find(|x| x.name == "UID").unwrap();
    assert_eq!(uid.value, "urn:uuid:4fbe8971-0bc3-424c-9c26-36c3e1eff6b1");
}

#[test]
fn a_windows_1252_file_from_outlook() {
    let p = people("outlook-1252.vcf");
    assert_eq!(p[0].display, "René Müller");
    assert_eq!(p[0].org, ["Café Exemple"]);
    // Quoted-printable bytes with no CHARSET that aren't UTF-8.
    assert_eq!(p[0].note, "Préfère le thé.");
    assert_eq!(
        p[0].emails[0].kinds,
        kinds(&["pref"]),
        "`internet` says nothing"
    );
}

#[test]
fn without_fn_the_name_comes_from_n_or_the_number() {
    let p = people("missing-fn.vcf");
    assert_eq!(p[0].display, "");
    assert_eq!(p[0].display_name(), "Hiro Nakamura");
    assert_eq!(p[1].display_name(), "555-0108");
}

#[test]
fn broken_cards_are_skipped_and_counted() {
    let r = read(&sample("broken.vcf"), 100);
    let names: Vec<String> = r.people.iter().map(Contact::display_name).collect();
    // The empty card, the one that never ended, and the one the file cut off.
    assert_eq!(names, ["Good One", "Good Two"]);
    assert_eq!(r.skipped, 3);
}

#[test]
fn not_a_vcard_file_reads_as_nobody() {
    let r = read(b"name,phone\nAna,555-0100\n", 100);
    assert!(r.people.is_empty());
    assert_eq!(r.skipped, 0);
    let r = read(&[0xff, 0xfe, 0x00, 0x41], 100);
    assert!(r.people.is_empty());
}

#[test]
fn people_are_new_with_the_time_given() {
    let p = read(&sample("v4.vcf"), 1234).people;
    assert_eq!((p[0].created, p[0].updated), (1234, 1234));
    let again = read(&sample("v4.vcf"), 1234).people;
    assert_ne!(p[0].id, again[0].id);
}

#[test]
fn every_sample_survives_export_and_import() {
    for name in [
        "android-2.1.vcf",
        "iphone-3.0.vcf",
        "v4.vcf",
        "outlook-1252.vcf",
        "missing-fn.vcf",
        "broken.vcf",
        "photo-indented-2.1.vcf",
    ] {
        let first = read(&sample(name), 100).people;
        let text = write(&first);
        let second = read(text.as_bytes(), 100);
        assert_eq!(second.skipped, 0, "{name}:\n{text}");
        assert_eq!(first.len(), second.people.len(), "{name}");
        for (a, b) in first.iter().zip(&second.people) {
            // FN is always written, so a person without one gets the name shown for them.
            let a = Contact {
                display: a.display_name(),
                ..a.clone()
            };
            assert!(same_person(&a, b), "{name}:\n{a:#?}\n{b:#?}\n{text}");
        }
    }
}

#[test]
fn export_is_vcard_3_0_with_crlf_and_short_lines() {
    let p = people("iphone-3.0.vcf");
    let text = write(&p);
    assert!(text.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:"));
    assert!(text.ends_with("END:VCARD\r\n"));
    assert!(!text.replace("\r\n", "").contains(['\r', '\n']));
    for line in text.split("\r\n") {
        assert!(line.len() <= 75, "{} bytes: {line}", line.len());
    }
    assert!(text.contains("ORG:Example Widgets\\, Inc.;Research\r\n"));
    // Each label is written with the value it names.
    assert!(text.contains("item1.EMAIL;TYPE=pref:Astrid.L@Example.org\r\n"));
    assert!(text.contains("item1.X-ABLABEL:_$!<Other>!$_\r\n"));
    assert!(text.contains("\r\nEMAIL;TYPE=work:astrid@example.com\r\n"));
    assert!(text.contains("item2.ADR;TYPE=home,pref:;;12 Example Street"));
    assert!(text.contains("item2.X-ABADR:se\r\n"));
    assert!(!text.contains("PRODID"));
}

#[test]
fn folding_never_splits_a_character() {
    let mut c = Contact::new(1);
    c.note = "日本語のメモ".repeat(40);
    let text = write(&[c.clone()]);
    for line in text.split("\r\n") {
        assert!(line.len() <= 75);
    }
    assert_eq!(read(text.as_bytes(), 1).people[0].note, c.note);
}

#[test]
fn a_2_1_photo_is_written_the_3_0_way() {
    let text = write(&people("android-2.1.vcf"));
    assert!(text.contains("PHOTO;ENCODING=b;TYPE=JPEG:"), "{text}");
    assert!(!text.contains("QUOTED-PRINTABLE"));
    assert!(!text.contains("CHARSET"));
}

#[test]
fn awkward_text_is_escaped() {
    let mut c = Contact::new(1);
    c.display = "Ana; the \\ one, again".into();
    c.note = "line one\nline two; with, marks".into();
    c.org = vec!["A;B".into()];
    let back = read(write(&[c.clone()]).as_bytes(), 1).people.remove(0);
    assert_eq!(back.display, c.display);
    assert_eq!(back.note, c.note);
    assert_eq!(back.org, c.org);
}

#[test]
fn kinds_with_odd_characters_are_cleaned_on_export() {
    let mut c = Contact::new(1);
    c.display = "Ana".into();
    c.phones = vec![Labeled {
        value: "555-0100".into(),
        kinds: kinds(&["cell", "my:own;kind"]),
        group: None,
    }];
    let text = write(&[c]);
    assert!(
        text.contains("TEL;TYPE=cell,myownkind:555-0100\r\n"),
        "{text}"
    );
}

fn one(vcf: &str) -> Contact {
    let mut r = read(vcf.as_bytes(), 1);
    assert_eq!((r.people.len(), r.skipped), (1, 0), "{vcf}");
    r.people.remove(0)
}

#[test]
fn a_birthday_without_a_year_is_written_the_apple_way() {
    let text = write(&people("v4.vcf"));
    assert!(
        text.contains("\r\nBDAY;X-APPLE-OMIT-YEAR=1604:1604-04-12\r\n"),
        "{text}"
    );
    assert!(!text.contains("--0412"));
    assert_eq!(read(text.as_bytes(), 1).people[0].birthday, "--0412");
}

#[test]
fn apple_and_google_birthdays_without_a_year_have_no_year() {
    let apple = one(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana\r\nBDAY;X-APPLE-OMIT-YEAR=1604:1604-03-14\r\nEND:VCARD\r\n",
    );
    assert_eq!(apple.birthday, "--0314");
    let text = write(&[apple]);
    assert!(text.contains("\r\nBDAY;X-APPLE-OMIT-YEAR=1604:1604-03-14\r\n"));
    assert_eq!(read(text.as_bytes(), 1).people[0].birthday, "--0314");
    let google = one("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana\r\nBDAY:--04-12\r\nEND:VCARD\r\n");
    assert_eq!(google.birthday, "--0412");
    // A real year is kept, whatever the mark says.
    let dated = one(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana\r\nBDAY;X-APPLE-OMIT-YEAR=1604:1990-03-14\r\nEND:VCARD\r\n",
    );
    assert_eq!(dated.birthday, "1990-03-14");
    assert!(write(&[dated]).contains("\r\nBDAY:1990-03-14\r\n"));
}

#[test]
fn a_photo_indented_by_four_spaces_and_started_on_the_next_line() {
    let p = people("photo-indented-2.1.vcf");
    let photo = p[0].extras.iter().find(|x| x.name == "PHOTO").unwrap();
    let android = people("android-2.1.vcf");
    let theirs = android[0]
        .extras
        .iter()
        .find(|x| x.name == "PHOTO")
        .unwrap();
    assert_eq!(photo.value, theirs.value);
    assert_eq!(values(&p[0].phones), ["555-0109"]);
}

#[test]
fn an_encoding_named_without_encoding_equals() {
    // 2.1 lets old phones leave out the parameter's name.
    let c = one("BEGIN:VCARD\r\nVERSION:2.1\r\nN:Virtanen;Aino\r\n\
         NOTE;QUOTED-PRINTABLE;CHARSET=UTF-8:Hyv=C3=A4=\r\n \
         =C3=A4 p=C3=A4iv=C3=A4=C3=A4\r\n\
         PHOTO;BASE64;JPEG:\r\n    AAECAwQF\r\n    BgcICQoL\r\n\r\nEND:VCARD\r\n");
    assert_eq!(c.note, "Hyvää päivää");
    let photo = c.extras.iter().find(|x| x.name == "PHOTO").unwrap();
    assert_eq!(photo.value, "AAECAwQFBgcICQoL");
    let text = write(std::slice::from_ref(&c));
    assert!(
        text.contains("PHOTO;ENCODING=b;TYPE=JPEG:AAECAwQFBgcICQoL\r\n"),
        "{text}"
    );
}

#[test]
fn a_list_in_a_name_part_stays_a_list() {
    let c = one(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:John Stevenson\r\nN:Stevenson;John;Philip,Paul;Dr.;Jr.,M.D.,A.C.P.\r\nEND:VCARD\r\n",
    );
    assert_eq!(c.name.additional, "Philip,Paul");
    let text = write(&[c]);
    assert!(
        text.contains("\r\nN:Stevenson;John;Philip,Paul;Dr.;Jr.,M.D.,A.C.P.\r\n"),
        "{text}"
    );
}

#[test]
fn a_number_is_not_escaped_like_text() {
    let text = write(&people("v4.vcf"));
    assert!(
        text.contains("\r\nTEL;TYPE=work:+1-555-0106;ext=12\r\n"),
        "{text}"
    );
}

#[test]
fn a_4_0_photo_link_is_written_the_3_0_way() {
    let text = write(&people("v4.vcf"));
    assert!(
        text.contains(
            "\r\nPHOTO;ENCODING=b;TYPE=JPEG:AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=\r\n"
        ),
        "{text}"
    );
    assert!(text.contains("\r\nLOGO;VALUE=uri:https://example.com/logo.png\r\n"));
    assert!(!text.contains("data:"));
}

#[test]
fn a_byte_order_mark_is_not_part_of_the_first_line() {
    let c = one("\u{feff}BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana\r\nEND:VCARD\r\n");
    assert_eq!(c.display, "Ana");
}

#[test]
fn quoted_printable_in_the_character_set_named() {
    let mut bytes = b"BEGIN:VCARD\r\nVERSION:2.1\r\nFN;CHARSET=ISO-8859-1;ENCODING=QUOTED-PRINTABLE:Ren=E9\r\nEND:VCARD\r\n".to_vec();
    bytes.extend(b"BEGIN:VCARD\r\nVERSION:2.1\r\nFN;CHARSET=windows-1251;ENCODING=QUOTED-PRINTABLE:=C8=E2=E0=ED\r\nEND:VCARD\r\n");
    assert_eq!(
        read(&bytes, 1)
            .people
            .iter()
            .map(|c| c.display.as_str())
            .collect::<Vec<_>>(),
        ["René", "Иван"]
    );
}

#[test]
fn google_escaped_links_and_mailto_addresses_are_cleaned() {
    let c = one(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana\r\nURL:http\\://example.com/ana\r\nEMAIL:mailto:ana@example.com\r\nEND:VCARD\r\n",
    );
    assert_eq!(values(&c.urls), ["http://example.com/ana"]);
    assert_eq!(values(&c.emails), ["ana@example.com"]);
}

#[test]
fn a_line_ending_in_equals_is_only_continued_when_quoted_printable() {
    let c = one(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana\r\nPHOTO;ENCODING=b;TYPE=JPEG:AAE=\r\nEND:VCARD\r\n",
    );
    let photo = c.extras.iter().find(|x| x.name == "PHOTO").unwrap();
    assert_eq!(photo.value, "AAE=");
}

#[test]
fn unfolding_takes_off_one_space_only() {
    let c = one("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana\r\nNOTE:a\r\n  b\r\nEND:VCARD\r\n");
    assert_eq!(c.note, "a b");
}

#[test]
fn a_card_with_only_a_link_title_birthday_nickname_or_photo_is_kept() {
    for line in [
        "URL:https://example.com",
        "TITLE:Chef",
        "BDAY:1990-01-02",
        "NICKNAME:Pepe",
        "PHOTO;ENCODING=b;TYPE=JPEG:AAE=",
    ] {
        one(&format!(
            "BEGIN:VCARD\r\nVERSION:3.0\r\n{line}\r\nEND:VCARD\r\n"
        ));
    }
    // An id alone is nothing to keep.
    let r = read(
        b"BEGIN:VCARD\r\nVERSION:4.0\r\nUID:urn:uuid:1\r\nKIND:individual\r\nEND:VCARD\r\n",
        1,
    );
    assert_eq!((r.people.len(), r.skipped), (0, 1));
}

#[test]
fn a_line_folded_many_times_is_read_in_one_pass() {
    // A stranger's file: a line with no colon, folded 100,000 times, each piece
    // ending in `=`. Joining it must not look at the whole line again each time.
    let mut text = String::from("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana\r\nX-JUNK");
    for _ in 0..100_000 {
        text.push_str("\r\n a=");
    }
    text.push_str("\r\nEND:VCARD\r\n");
    let start = std::time::Instant::now();
    let r = read(text.as_bytes(), 100);
    let took = start.elapsed();
    assert!(took < std::time::Duration::from_secs(2), "{took:?}");
    assert_eq!((r.people.len(), r.skipped), (1, 0));
}

#[test]
fn a_file_with_too_many_cards_reads_the_first_ones() {
    let mut text = String::new();
    for i in 0..MAX_CARDS + 3 {
        text.push_str(&format!(
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:P{i}\r\nEND:VCARD\r\n"
        ));
    }
    let r = read(text.as_bytes(), 100);
    assert_eq!(r.people.len(), MAX_CARDS);
    assert_eq!(r.skipped, 3);
}
