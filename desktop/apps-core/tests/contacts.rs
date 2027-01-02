use pikko_apps_core::contacts::*;
use std::path::Path;
use tempfile::tempdir;
use uuid::Uuid;

fn person(display: &str) -> Contact {
    Contact {
        display: display.into(),
        ..Contact::new(100)
    }
}

fn with_phone(mut c: Contact, number: &str) -> Contact {
    c.phones.push(Labeled {
        value: number.into(),
        ..Labeled::default()
    });
    c
}

fn with_email(mut c: Contact, email: &str) -> Contact {
    c.emails.push(Labeled {
        value: email.into(),
        ..Labeled::default()
    });
    c
}

fn names(people: &[Contact]) -> Vec<String> {
    people.iter().map(Contact::display_name).collect()
}

fn names_of(found: &[&Contact]) -> Vec<String> {
    found.iter().map(|c| c.display_name()).collect()
}

fn store() -> (tempfile::TempDir, ContactsStore) {
    let d = tempdir().unwrap();
    let s = ContactsStore::open(d.path()).unwrap();
    (d, s)
}

// The store

#[test]
fn saved_people_come_back_sorted_by_name_ignoring_case_and_accents() {
    let (_d, s) = store();
    for c in [
        person("zoë"),
        person("Émile"),
        person("adam"),
        with_phone(Contact::new(1), ""),
        person("Bea"),
    ] {
        s.save(&c).unwrap();
    }
    // The one with nothing to call them by goes last.
    assert_eq!(
        names(&s.list().unwrap()),
        ["adam", "Bea", "Émile", "zoë", ""]
    );
}

#[test]
fn get_returns_what_was_saved() {
    let (_d, s) = store();
    let c = with_email(person("Ana"), "ana@example.com");
    s.save(&c).unwrap();
    assert_eq!(s.get(c.id).unwrap(), c);
}

#[test]
fn files_that_are_not_people_are_left_out() {
    let (d, s) = store();
    let c = person("Ana");
    s.save(&c).unwrap();
    std::fs::write(d.path().join("notes.json"), "{}").unwrap();
    std::fs::write(
        d.path().join(format!("{}.json", Uuid::new_v4())),
        "not json",
    )
    .unwrap();
    // A file whose name and contents disagree.
    let other = person("Ben");
    std::fs::write(
        d.path().join(format!("{}.json", Uuid::new_v4())),
        serde_json::to_vec(&other).unwrap(),
    )
    .unwrap();
    assert_eq!(names(&s.list().unwrap()), ["Ana"]);
}

#[test]
fn a_person_too_big_to_save_is_refused() {
    let (_d, s) = store();
    let mut c = person("Ana");
    c.note = "x".repeat(MAX_CONTACT_BYTES);
    assert!(matches!(s.save(&c), Err(ContactsError::TooBig)));
    assert!(s.list().unwrap().is_empty());
}

#[test]
fn delete_moves_to_the_bin_and_restore_brings_back() {
    let (d, s) = store();
    let c = person("Ana");
    s.save(&c).unwrap();
    s.delete(c.id).unwrap();
    assert!(s.list().unwrap().is_empty());
    assert!(
        d.path()
            .join("deleted")
            .join(format!("{}.json", c.id))
            .exists()
    );
    s.restore(c.id).unwrap();
    assert_eq!(s.get(c.id).unwrap(), c);
}

#[test]
fn restore_never_overwrites_a_person() {
    let (_d, s) = store();
    let c = person("Ana");
    s.save(&c).unwrap();
    s.delete(c.id).unwrap();
    s.save(&person_with_id(c.id, "Ana again")).unwrap();
    assert!(s.restore(c.id).is_err());
    assert_eq!(s.get(c.id).unwrap().display, "Ana again");
}

fn person_with_id(id: Uuid, display: &str) -> Contact {
    Contact {
        id,
        ..person(display)
    }
}

#[test]
fn the_bin_clock_starts_at_deletion_not_at_the_last_save() {
    let (d, s) = store();
    let c = person("Ana");
    s.save(&c).unwrap();
    let forty_days_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
    std::fs::File::options()
        .write(true)
        .open(d.path().join(format!("{}.json", c.id)))
        .unwrap()
        .set_modified(forty_days_ago)
        .unwrap();
    s.delete(c.id).unwrap();
    assert_eq!(s.purge_deleted(now() + 86_400), 0);
    s.restore(c.id).unwrap();
}

#[test]
fn purge_removes_merges_that_can_no_longer_be_undone() {
    let (d, s) = store();
    let a = person("Ana");
    let b = person("Ana R");
    s.save(&a).unwrap();
    s.save(&b).unwrap();
    let m = s.merge(&[a.id, b.id], 900).unwrap();
    let merges = d.path().join("merges");
    std::fs::write(merges.join("junk.json"), "not json").unwrap();
    // Nothing is old enough yet, so the merge stays.
    assert_eq!(s.purge_deleted(now()), 0);
    assert!(merges.join(format!("{}.json", m.id)).exists());
    std::fs::remove_file(d.path().join("deleted").join(format!("{}.json", b.id))).unwrap();
    s.purge_deleted(now());
    assert_eq!(std::fs::read_dir(&merges).unwrap().count(), 0);
}

#[test]
fn the_bin_is_emptied_after_30_days() {
    let (_d, s) = store();
    let c = person("Ana");
    s.save(&c).unwrap();
    s.delete(c.id).unwrap();
    let now = now();
    assert_eq!(s.purge_deleted(now + 29 * 86_400), 0);
    assert_eq!(s.purge_deleted(now + 31 * 86_400), 1);
    assert!(s.restore(c.id).is_err());
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[test]
fn import_adds_everyone_and_counts_what_it_skipped() {
    let (_d, s) = store();
    let bytes =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/contacts/broken.vcf"))
            .unwrap();
    let done = s.import_vcf(&bytes, 500).unwrap();
    assert_eq!(done.added.len(), 2);
    assert_eq!(done.skipped, 3);
    let all = s.list().unwrap();
    assert_eq!(names(&all), ["Good One", "Good Two"]);
    assert!(all.iter().all(|c| c.created == 500));
}

#[test]
fn import_skips_a_person_too_big_to_keep() {
    let (_d, s) = store();
    let big = "x".repeat(MAX_CONTACT_BYTES);
    let vcf = format!(
        "BEGIN:VCARD\nVERSION:3.0\nFN:Big\nNOTE:{big}\nEND:VCARD\nBEGIN:VCARD\nVERSION:3.0\nFN:Small\nEND:VCARD\n"
    );
    let done = s.import_vcf(vcf.as_bytes(), 1).unwrap();
    assert_eq!((done.added.len(), done.skipped), (1, 1));
    assert_eq!(names(&s.list().unwrap()), ["Small"]);
}

fn sample(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/contacts")
            .join(name),
    )
    .unwrap()
}

#[test]
fn a_file_read_twice_adds_nobody_again() {
    let (_d, s) = store();
    let first = s.import_vcf(&sample("iphone-3.0.vcf"), 1).unwrap();
    assert!(!first.added.is_empty());
    assert_eq!((first.already, first.stopped), (0, None));
    let again = s.import_vcf(&sample("iphone-3.0.vcf"), 2).unwrap();
    assert_eq!((again.added.len(), again.already), (0, first.added.len()));

    // One detail more, and it's somebody else until they're merged.
    let mut c = s.get(first.added[0]).unwrap();
    c.note.push('!');
    s.save(&c).unwrap();
    let third = s.import_vcf(&sample("iphone-3.0.vcf"), 3).unwrap();
    assert_eq!(
        (third.added.len(), third.already),
        (1, first.added.len() - 1)
    );
}

#[test]
fn finding_who_is_new_in_files_saves_nobody() {
    let (_d, s) = store();
    let mut found = s.find_new().unwrap();
    found.read(&sample("broken.vcf"), 1);
    found.read(&sample("iphone-3.0.vcf"), 1);
    // Somebody in two of the files is one person.
    found.read(&sample("broken.vcf"), 1);
    assert_eq!(
        names(&found.people),
        ["Good One", "Good Two", "Dr. Astrid Maria Lindqvist"]
    );
    assert_eq!((found.already, found.skipped), (2, 6));
    assert!(s.list().unwrap().is_empty());

    // Somebody who came in meanwhile isn't added again.
    s.import_vcf(&sample("iphone-3.0.vcf"), 2).unwrap();
    let done = s.add_new(&found.people).unwrap();
    assert_eq!((done.added.len(), done.already), (2, 1));
    assert_eq!(s.list().unwrap().len(), 3);
}

#[test]
fn people_who_were_exported_are_here_already() {
    let (_d, s) = store();
    let mut ana = with_phone(Contact::new(1), "555-0101");
    ana.name.given = "Ana".into();
    ana.birthday = "--0402".into();
    let nameless = with_email(Contact::new(1), "bo@example.com");
    for c in [&ana, &nameless] {
        s.save(c).unwrap();
    }
    let file = pikko_apps_core::vcard::write(&s.list().unwrap());
    let done = s.import_vcf(file.as_bytes(), 2).unwrap();
    assert_eq!((done.added.len(), done.already), (0, 2));
}

// What a number is for, and birthdays

#[test]
fn a_number_is_called_by_its_label_or_its_kinds() {
    let label = |words: &str| Extra {
        group: Some("item1".into()),
        name: "X-ABLABEL".into(),
        params: vec![],
        value: words.into(),
    };
    let own = |words: &str| Kind::Own(words.into());
    for (kinds, words, want) in [
        (vec!["cell", "pref"], None, Kind::Mobile),
        (vec!["iphone", "cell"], None, Kind::Mobile),
        (vec!["home"], None, Kind::Home),
        (vec!["pref", "work"], None, Kind::Work),
        (vec![], None, Kind::Other),
        (vec!["x-odd"], None, Kind::Other),
        (vec!["fax", "work"], None, own("Work fax")),
        (vec!["pager"], None, own("Pager")),
        (vec!["home"], Some("Beach\\, east"), own("Beach, east")),
        (vec![], Some("_$!<Other>!$_"), own("Other")),
        (vec!["home"], Some("  "), Kind::Home),
    ] {
        let kinds: Vec<String> = kinds.into_iter().map(str::to_string).collect();
        let extras: Vec<Extra> = words.map(label).into_iter().collect();
        assert_eq!(kind_of(&kinds, Some("item1"), &extras), want, "{kinds:?}");
    }
    // Another value's label isn't this one's.
    assert_eq!(kind_of(&[], Some("item2"), &[label("Beach")]), Kind::Other);
    assert_eq!(kind_of(&[], None, &[label("Beach")]), Kind::Other);
}

#[test]
fn a_label_goes_with_its_number() {
    let extra = |group: &str, name: &str| Extra {
        group: Some(group.into()),
        name: name.into(),
        params: vec![],
        value: "x".into(),
    };
    let mut c = with_phone(person("Ana"), "555-0101");
    c.phones[0].group = Some("item1".into());
    c.extras = vec![
        extra("item1", "X-ABLABEL"),
        extra("item2", "X-ABLABEL"),
        extra("item3", "X-ABADR"),
        extra("item4", "X-ABDATE"),
        extra("item4", "X-ABLABEL"),
    ];
    c.drop_loose_labels();
    let left: Vec<(&str, &str)> = c
        .extras
        .iter()
        .map(|x| (x.group.as_deref().unwrap(), x.name.as_str()))
        .collect();
    assert_eq!(
        left,
        [
            ("item1", "X-ABLABEL"),
            ("item4", "X-ABDATE"),
            ("item4", "X-ABLABEL")
        ]
    );
}

#[test]
fn birthdays_are_read_however_they_are_written() {
    let day = |day, month, year| Some(Day { day, month, year });
    for (text, want) in [
        ("1990-04-02", day(2, 4, Some(1990))),
        ("19900402", day(2, 4, Some(1990))),
        ("1990-04-02T00:00:00Z", day(2, 4, Some(1990))),
        ("--0402", day(2, 4, None)),
        ("--04-02", day(2, 4, None)),
        ("--0229", day(29, 2, None)),
        ("1990-04", None),
        ("1990-02-29", None),
        ("--0431", None),
        ("in spring", None),
        ("", None),
    ] {
        assert_eq!(Day::read(text), want, "{text}");
    }
    assert_eq!(Day::new(2, 4, Some(1990)).unwrap().written(), "1990-04-02");
    assert_eq!(Day::new(2, 4, None).unwrap().written(), "--0402");
    assert_eq!(Day::new(31, 4, None), None);
}

// Search

#[test]
fn search_ignores_case_and_accents_and_needs_every_word() {
    let mut astrid = person("Astrid Lindqvist");
    astrid.org = vec!["Example Widgets".into()];
    let people = vec![
        person("José Álvarez"),
        astrid,
        with_email(person("Mei Chen"), "mei.chen@example.com"),
    ];
    assert_eq!(names_of(&search(&people, "jose")), ["José Álvarez"]);
    assert_eq!(
        names_of(&search(&people, "ÁLVAREZ  josé")),
        ["José Álvarez"]
    );
    assert_eq!(names_of(&search(&people, "widgets")), ["Astrid Lindqvist"]);
    assert_eq!(names_of(&search(&people, "mei.chen@")), ["Mei Chen"]);
    let mut chef = person("Ben");
    chef.title = "Head Chef".into();
    assert_eq!(names_of(&search(&[chef], "chef")), ["Ben"]);
    assert!(search(&people, "jose chen").is_empty());
    assert_eq!(search(&people, "   ").len(), 3);
}

#[test]
fn search_finds_numbers_however_they_are_written() {
    let people = vec![
        with_phone(person("Ana"), "+971 (50) 123-4567"),
        with_phone(person("Ben"), "555 0100"),
    ];
    assert_eq!(names_of(&search(&people, "123 45")), ["Ana"]);
    assert_eq!(names_of(&search(&people, "501234567")), ["Ana"]);
    assert_eq!(names_of(&search(&people, "+971-50")), ["Ana"]);
    // Two digits are too few to mean a number.
    assert!(search(&people, "55").is_empty());
}

// Duplicates

#[test]
fn people_sharing_an_email_a_number_or_a_name_are_grouped() {
    let a = with_email(person("Ana Ruiz"), "Ana@Example.com");
    let b = with_email(person("A. Ruiz"), "ana@example.com ");
    let c = with_phone(person("Ben"), "+971 50 123 4567");
    let d = with_phone(person("Benjamin"), "050 123 4567");
    let e = person("Chen Mei");
    let f = person("chen  mei");
    let g = person("Somebody else");
    let people = vec![
        a.clone(),
        b.clone(),
        c.clone(),
        d.clone(),
        e.clone(),
        f.clone(),
        g,
    ];
    assert_eq!(
        duplicates(&people),
        [
            Duplicates {
                ids: vec![a.id, b.id],
                because: vec![SameBecause::Email]
            },
            Duplicates {
                ids: vec![c.id, d.id],
                because: vec![SameBecause::Phone]
            },
            Duplicates {
                ids: vec![e.id, f.id],
                because: vec![SameBecause::Name]
            },
        ]
    );
}

#[test]
fn a_chain_of_shared_details_is_one_group() {
    let a = with_email(person("Ana"), "ana@example.com");
    let b = with_phone(
        with_email(person("Ana R"), "ana@example.com"),
        "555 0100 123",
    );
    let c = with_phone(person("Mum"), "5550100123");
    let groups = duplicates(&[a.clone(), b.clone(), c.clone()]);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].ids, [a.id, b.id, c.id]);
    assert_eq!(groups[0].because, [SameBecause::Email, SameBecause::Phone]);
}

#[test]
fn short_numbers_and_made_up_names_are_not_duplicates() {
    // Short codes are shared by many: never a sign of the same person.
    let a = with_phone(person("Taxi"), "112");
    let b = with_phone(person("Pizza"), "112");
    // Shown by the same number, but neither was given a name.
    let c = with_phone(Contact::new(1), "555-0100");
    let d = with_phone(Contact::new(1), "555-0199");
    // Shown by the same organisation, but different people.
    let mut e = with_phone(Contact::new(1), "555-0111");
    e.org = vec!["Example Co".into()];
    let mut f = with_phone(Contact::new(1), "555-0122");
    f.org = vec!["Example Co".into()];
    assert!(duplicates(&[a, b, c, d, e, f]).is_empty());
    // The same address and no name: the same only by the address.
    let g = with_email(Contact::new(1), "info@example.com");
    let h = with_email(Contact::new(1), "info@example.com");
    assert_eq!(
        duplicates(&[g.clone(), h.clone()]),
        [Duplicates {
            ids: vec![g.id, h.id],
            because: vec![SameBecause::Email]
        }]
    );
}

#[test]
fn numbers_that_differ_in_the_last_nine_digits_are_not_the_same() {
    // The 8th and the 9th digit from the end.
    let a = with_phone(person("Ana"), "+971 50 123 4567");
    let b = with_phone(person("Ben"), "+971 51 123 4567");
    let c = with_phone(person("Cai"), "+971 40 123 4567");
    assert!(duplicates(&[a, b, c]).is_empty());
}

#[test]
fn numbers_with_a_country_code_are_compared_by_all_their_digits() {
    // Ten digits after the country code: the last nine are the same (#726).
    let a = with_phone(person("Ana"), "+1 212 555 0123");
    let b = with_phone(person("Ana"), "+1 312 555 0123");
    let groups = duplicates(&[a.clone(), b.clone()]);
    assert_eq!(groups.len(), 1, "the same name");
    assert_eq!(groups[0].because, [SameBecause::Name]);
    let m = merged(&[a, b], 900);
    let numbers: Vec<&str> = m.phones.iter().map(|p| p.value.as_str()).collect();
    assert_eq!(numbers, ["+1 212 555 0123", "+1 312 555 0123"]);
}

#[test]
fn one_number_written_in_different_ways_is_one_number() {
    let ways = [
        "+1 212 555 0123",
        "001 (212) 555-0123",
        "+12125550123",
        "212-555-0123",
    ];
    let people: Vec<Contact> = ways
        .iter()
        .zip(["Ana", "Ben", "Cai", "Dee"])
        .map(|(n, name)| with_phone(person(name), n))
        .collect();
    let groups = duplicates(&people);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].ids.len(), 4);
    assert_eq!(groups[0].because, [SameBecause::Phone]);
    assert_eq!(merged(&people, 900).phones.len(), 1);

    // A "(0)" before the area code is left out when the number is dialled.
    let uk = [
        with_phone(person("Eve"), "+44 (0)20 7946 0018"),
        with_phone(person("Fay"), "+44 20 7946 0018"),
        with_phone(person("Gus"), "0044 20 7946 0018"),
    ];
    let groups = duplicates(&uk);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].ids.len(), 3);
    assert_eq!(merged(&uk, 900).phones.len(), 1);
    // Also when fewer than nine digits follow it.
    let berlin = [
        with_phone(person("Hal"), "+49 (0)30 123456"),
        with_phone(person("Ida"), "+49 30 123456"),
    ];
    assert_eq!(duplicates(&berlin).len(), 1);
    assert_eq!(merged(&berlin, 900).phones.len(), 1);
}

#[test]
fn a_local_number_matches_the_number_from_abroad_that_ends_with_it() {
    // A local number is the number from abroad whose digits end with its own, a leading 0
    // left out: 212 555 0123 can be +1 212 555 0123, not +1 312 555 0123.
    let a = with_phone(person("Ana"), "+1 212 555 0123");
    let b = with_phone(person("Ben"), "+1 312 555 0123");
    let c = with_phone(person("Cai"), "212 555 0123");
    let groups = duplicates(&[a.clone(), b.clone(), c.clone()]);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].ids, [a.id, c.id]);
    assert_eq!(groups[0].because, [SameBecause::Phone]);
    // Merged, the local number takes its country code; the other number is kept.
    let m = merged(&[c, a, b], 900);
    let numbers: Vec<&str> = m.phones.iter().map(|p| p.value.as_str()).collect();
    assert_eq!(numbers, ["+1 212 555 0123", "+1 312 555 0123"]);
    // A trunk 0, as in the UK or the Emirates.
    for (local, abroad) in [
        ("020 7946 0018", "+44 20 7946 0018"),
        ("050 123 4567", "+971 50 123 4567"),
    ] {
        let people = [
            with_phone(person("Dee"), local),
            with_phone(person("Eli"), abroad),
        ];
        assert_eq!(duplicates(&people).len(), 1, "{local} and {abroad}");
        assert_eq!(merged(&people, 900).phones.len(), 1, "{local} and {abroad}");
    }
}

#[test]
fn a_local_number_from_another_area_is_another_number() {
    // The same last nine digits, but 312 555 0123 can't be +1 212 555 0123.
    let a = with_phone(person("Ana"), "312 555 0123");
    let b = with_phone(person("Ben"), "+1 212 555 0123");
    assert!(duplicates(&[a.clone(), b.clone()]).is_empty());
    for people in [[a.clone(), b.clone()], [b, a]] {
        let m = merged(&people, 900);
        let mut numbers: Vec<&str> = m.phones.iter().map(|p| p.value.as_str()).collect();
        numbers.sort_unstable();
        assert_eq!(numbers, ["+1 212 555 0123", "312 555 0123"]);
    }
}

#[test]
fn two_local_numbers_from_different_areas_are_two_numbers() {
    // The same last nine digits: 212 555 0123 and 312 555 0123 are still different numbers.
    let a = with_phone(person("Ana"), "212 555 0123");
    let b = with_phone(person("Ben"), "312 555 0123");
    assert!(duplicates(&[a.clone(), b.clone()]).is_empty());
    for people in [[a.clone(), b.clone()], [b, a]] {
        let mut numbers: Vec<String> = merged(&people, 900)
            .phones
            .into_iter()
            .map(|p| p.value)
            .collect();
        numbers.sort_unstable();
        assert_eq!(numbers, ["212 555 0123", "312 555 0123"]);
    }
    // One with its trunk 0 and one without is one number.
    let c = with_phone(person("Cai"), "050 123 4567");
    let d = with_phone(person("Dee"), "50 123 4567");
    assert_eq!(duplicates(&[c.clone(), d.clone()]).len(), 1);
    assert_eq!(merged(&[c, d], 900).phones.len(), 1);
}

#[test]
fn a_number_dialled_with_another_international_prefix_is_the_same() {
    // 011 is how the United States dials abroad: no + or 00, but the country code is there.
    let a = with_phone(person("Ana"), "011 44 20 7946 0018");
    let b = with_phone(person("Ben"), "+44 20 7946 0018");
    let groups = duplicates(&[a.clone(), b.clone()]);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].because, [SameBecause::Phone]);
    assert_eq!(merged(&[a, b], 900).phones.len(), 1);
}

#[test]
fn a_short_number_that_two_longer_ones_end_with_loses_neither() {
    // 501 234 567 could be either longer number, which aren't the same as each other: both are
    // kept, whatever the order, and the short one goes into one of them.
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for (numbers, longer) in [
        (
            ["501 234 567", "971 501 234 567", "44 501 234 567"],
            ["44 501 234 567", "971 501 234 567"],
        ),
        (
            ["501 234 567", "971 501 234 567", "+44 501 234 567"],
            ["+44 501 234 567", "971 501 234 567"],
        ),
    ] {
        for order in orders {
            let people: Vec<Contact> = order
                .iter()
                .map(|&i| with_phone(person("Ana"), numbers[i]))
                .collect();
            assert_eq!(duplicates(&people).len(), 1);
            let mut kept: Vec<String> = merged(&people, 900)
                .phones
                .into_iter()
                .map(|p| p.value)
                .collect();
            kept.sort_unstable();
            assert_eq!(kept, longer, "{order:?}");
        }
    }
}

#[test]
fn a_number_thousands_share_is_quick() {
    // A company's number on every card, as many as one file can add. Comparing every two of
    // them would take 200 million steps, and keep a reason for each.
    for number in ["020 7946 0018", "+44 20 7946 0018"] {
        let mut people: Vec<Contact> = (0..20_000)
            .map(|i| with_phone(person(&format!("Person {i}")), number))
            .collect();
        people.push(with_phone(person("Ana"), "20 7946 0018"));
        let start = std::time::Instant::now();
        let groups = duplicates(&people);
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].ids.len(), 20_001);
        assert_eq!(groups[0].because, [SameBecause::Phone]);
    }
}

#[test]
fn a_number_that_goes_into_another_keeps_its_label() {
    let mut office = with_phone(person("Ana"), "050 123 4567");
    office.phones[0].group = Some("item1".into());
    office.extras.push(Extra {
        group: Some("item1".into()),
        name: "X-ABLABEL".into(),
        params: vec![],
        value: "Office".into(),
    });
    let abroad = with_phone(person("Ana"), "+971 50 123 4567");
    let labels = |c: &Contact| c.extras.iter().filter(|x| x.name == "X-ABLABEL").count();
    let shown = |c: &Contact| {
        let [p] = c.phones.as_slice() else {
            panic!("{:?}", c.phones)
        };
        assert_eq!(p.value, "+971 50 123 4567");
        kind_of(&p.kinds, p.group.as_deref(), &c.extras)
    };
    for people in [[office.clone(), abroad.clone()], [abroad, office.clone()]] {
        let m = merged(&people, 900);
        assert_eq!(shown(&m), Kind::Own("Office".into()));
        assert_eq!(labels(&m), 1);
        // The same person merged in again leaves no label without its number.
        let again = merged(&[m, office.clone()], 901);
        assert_eq!(shown(&again), Kind::Own("Office".into()));
        assert_eq!(labels(&again), 1, "{:?}", again.extras);
    }
}

// Merging

#[test]
fn merged_keeps_every_detail_once() {
    let mut a = with_phone(person("Ana Ruiz"), "+971 50 123 4567");
    a.created = 50;
    a.phones[0].kinds = vec!["cell".into()];
    a.note = "Likes tea.".into();
    a.extras.push(Extra {
        group: None,
        name: "UID".into(),
        params: vec![],
        value: "a".into(),
    });
    let mut b = with_email(with_phone(person(""), "050 123 4567"), "ana@example.com");
    b.created = 20;
    b.name.family = "Ruiz".into();
    b.phones[0].kinds = vec!["pref".into()];
    b.org = vec!["Example Co".into()];
    b.note = "Likes tea.".into();
    b.extras.push(Extra {
        group: None,
        name: "UID".into(),
        params: vec![],
        value: "b".into(),
    });
    let mut c = with_email(person("Ana"), "ANA@example.com");
    c.note = "Has a cat.".into();
    let home = Address {
        street: "1 Main St.".into(),
        ..Address::default()
    };
    let photo = Extra {
        group: None,
        name: "PHOTO".into(),
        params: vec![],
        value: "AAE=".into(),
    };
    a.addresses.push(home.clone());
    b.addresses.push(home.clone());
    a.extras.push(photo.clone());
    c.extras.push(photo.clone());
    let m = merged(&[a.clone(), b.clone(), c], 900);
    assert_eq!(m.addresses, [home]);
    assert_eq!(m.extras.iter().filter(|x| **x == photo).count(), 1);
    assert!(m.id != a.id && m.id != b.id);
    assert_eq!((m.created, m.updated), (20, 900));
    assert_eq!(m.display, "Ana Ruiz");
    assert_eq!(m.name.family, "Ruiz");
    assert_eq!(m.org, ["Example Co"]);
    assert_eq!(m.phones.len(), 1, "{:?}", m.phones);
    assert_eq!(m.phones[0].kinds, ["cell", "pref"]);
    assert_eq!(m.emails.len(), 1);
    assert_eq!(m.note, "Likes tea.\n\nHas a cat.");
    let uids: Vec<&str> = m
        .extras
        .iter()
        .filter(|x| x.name == "UID")
        .map(|x| x.value.as_str())
        .collect();
    assert_eq!(uids, ["a"]);
}

#[test]
fn merge_then_unmerge_puts_everyone_back_exactly() {
    let (_d, s) = store();
    let a = with_email(person("Ana"), "ana@example.com");
    let b = with_phone(person("Ana Ruiz"), "555 0100 123");
    s.save(&a).unwrap();
    s.save(&b).unwrap();
    let m = s.merge(&[a.id, b.id], 900).unwrap();
    assert_eq!(names(&s.list().unwrap()), ["Ana"]);
    assert_eq!(s.get(m.id).unwrap(), m);
    let edited = Contact {
        note: "Changed after the merge.".into(),
        ..m.clone()
    };
    s.save(&edited).unwrap();

    let back = s.unmerge(m.id).unwrap();
    assert_eq!(back, [a.id, b.id]);
    assert_eq!(s.get(a.id).unwrap(), a);
    assert_eq!(s.get(b.id).unwrap(), b);
    assert_eq!(s.list().unwrap().len(), 2);
    // The merged person waits in the bin, with any changes made to it.
    s.restore(m.id).unwrap();
    assert_eq!(s.get(m.id).unwrap(), edited);
    // And the merge can't be undone twice.
    assert!(s.unmerge(m.id).is_err());
}

#[test]
fn merge_needs_two_different_people() {
    let (_d, s) = store();
    let a = person("Ana");
    s.save(&a).unwrap();
    assert!(s.merge(&[a.id], 1).is_err());
    assert!(s.merge(&[a.id, a.id], 1).is_err());
    assert!(s.merge(&[a.id, Uuid::new_v4()], 1).is_err());
    assert_eq!(s.get(a.id).unwrap(), a, "nothing changed");
    assert_eq!(s.list().unwrap().len(), 1);
}

#[test]
fn a_merge_that_fails_changes_nothing() {
    let (d, s) = store();
    let everyone = [person("Ana"), person("Ana R"), person("Ana Ruiz")];
    for c in &everyone {
        s.save(c).unwrap();
    }
    let ids = everyone.each_ref().map(|c| c.id);
    let merges = d.path().join("merges");
    let unchanged = || {
        assert_eq!(names(&s.list().unwrap()), ["Ana", "Ana R", "Ana Ruiz"]);
        for c in &everyone {
            assert_eq!(s.get(c.id).unwrap(), *c);
        }
    };

    // The last one can't be moved to the bin: a folder has its name there.
    let taken = d.path().join("deleted").join(format!("{}.json", ids[2]));
    std::fs::create_dir(&taken).unwrap();
    assert!(s.merge(&ids, 900).is_err());
    unchanged();
    assert_eq!(std::fs::read_dir(&merges).unwrap().count(), 0);
    std::fs::remove_dir(&taken).unwrap();

    // What it did can't be written down.
    std::fs::remove_dir(&merges).unwrap();
    std::fs::write(&merges, "").unwrap();
    assert!(s.merge(&ids, 900).is_err());
    unchanged();
    std::fs::remove_file(&merges).unwrap();
    std::fs::create_dir(&merges).unwrap();

    assert!(s.merge(&ids, 900).is_ok());
    assert_eq!(names(&s.list().unwrap()), ["Ana"]);
}

#[test]
fn unmerge_changes_nothing_once_an_original_has_left_the_bin() {
    let (_d, s) = store();
    let a = person("Ana");
    let b = person("Ana R");
    s.save(&a).unwrap();
    s.save(&b).unwrap();
    let m = s.merge(&[a.id, b.id], 900).unwrap();
    let t = now();
    assert_eq!(s.purge_deleted(t + 31 * 86_400), 2);
    assert!(s.unmerge(m.id).is_err());
    assert_eq!(names(&s.list().unwrap()), ["Ana"]);
    assert_eq!(s.get(m.id).unwrap(), m);
}

#[test]
fn unmerge_refuses_when_an_original_was_restored_by_hand() {
    let (_d, s) = store();
    let a = person("Ana");
    let b = person("Ana R");
    s.save(&a).unwrap();
    s.save(&b).unwrap();
    let m = s.merge(&[a.id, b.id], 900).unwrap();
    s.restore(a.id).unwrap();
    assert!(s.unmerge(m.id).is_err());
    // Nothing moved: Ana is back, Ana R is still in the bin, the merged person is still here.
    assert!(s.get(a.id).is_ok());
    assert!(s.get(b.id).is_err());
    assert!(s.get(m.id).is_ok());
}

// Folding

#[test]
fn fold_drops_case_accents_and_extra_spaces() {
    assert_eq!(fold("  José   ÁLVAREZ "), "jose alvarez");
    assert_eq!(fold("Ångström"), "angstrom");
    assert_eq!(fold("日本"), "日本");
    assert_eq!(phone_digits("+971 (50) 123-4567"), "971501234567");
}

#[test]
fn unmerge_is_all_or_nothing_when_only_a_later_original_is_gone() {
    let (d, s) = store();
    let a = person("Ana");
    let b = person("Ana R");
    s.save(&a).unwrap();
    s.save(&b).unwrap();
    let m = s.merge(&[a.id, b.id], 900).unwrap();
    // Ana is still in the bin; Ana R has gone from it.
    std::fs::remove_file(d.path().join("deleted").join(format!("{}.json", b.id))).unwrap();
    assert!(s.unmerge(m.id).is_err());
    assert!(s.get(a.id).is_err(), "Ana must not come back on her own");
    assert_eq!(names(&s.list().unwrap()), ["Ana"]);
    assert_eq!(s.get(m.id).unwrap(), m);
}

#[test]
fn merged_keeps_each_label_with_its_own_value() {
    let label = |group: &str, value: &str| Extra {
        group: Some(group.into()),
        name: "X-ABLABEL".into(),
        params: vec![],
        value: value.into(),
    };
    let mut a = with_email(person("Ana"), "ana@example.com");
    a.emails[0].group = Some("item1".into());
    a.extras.push(label("item1", "School"));
    let mut b = with_email(person("Ana"), "ana@work.example");
    b.emails[0].group = Some("item1".into());
    b.extras.push(label("item1", "Work"));
    // The first person read twice: nothing new, so nothing is renamed.
    let m = merged(&[a.clone(), b, a], 1);
    assert_eq!(m.emails[0].group.as_deref(), Some("item1"));
    assert_eq!(m.emails[1].group.as_deref(), Some("item2"));
    assert_eq!(m.extras, [label("item1", "School"), label("item2", "Work")]);
}
