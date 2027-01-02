//! The rights check: manifests ask for namespaces, the hand-written table
//! gives them.

use plutos_app::rights::{Grants, RightsError, check};

fn claims(list: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    list.iter()
        .map(|(id, owns)| (id.to_string(), owns.iter().map(|s| s.to_string()).collect()))
        .collect()
}

const NO_EXEMPT: &[(&str, &str)] = &[];

#[test]
fn a_granted_claim_passes() {
    let grants = Grants {
        namespaces: &[("org.x.Zip", &["zip", "zip_job"]), ("org.x.Term", &[])],
        exempt: &[("org.x.Term", "a native window")],
    };
    assert_eq!(
        check(&claims(&[("org.x.Zip", &["zip", "zip_job"])]), &grants),
        Ok(())
    );
    // A claim may ask for less than the table gives.
    assert_eq!(check(&claims(&[("org.x.Zip", &["zip"])]), &grants), Ok(()));
}

#[test]
fn not_granted() {
    let grants = Grants {
        namespaces: &[("org.x.Zip", &["zip"])],
        exempt: NO_EXEMPT,
    };
    assert_eq!(
        check(&claims(&[("org.x.Zip", &["zip", "files"])]), &grants),
        Err(vec![RightsError::NotGranted {
            app: "org.x.Zip".into(),
            ns: "files".into()
        }])
    );
    // An app the table doesn't name gets nothing.
    assert_eq!(
        check(
            &claims(&[("org.x.Zip", &["zip"]), ("org.x.Hello", &["hello"])]),
            &grants
        ),
        Err(vec![RightsError::NotGranted {
            app: "org.x.Hello".into(),
            ns: "hello".into()
        }])
    );
    // A page-only app the table doesn't name needs no line.
    assert_eq!(
        check(
            &claims(&[("org.x.Zip", &["zip"]), ("org.x.Page", &[])]),
            &grants
        ),
        Ok(())
    );
}

#[test]
fn claimed_twice() {
    let grants = Grants {
        namespaces: &[("org.x.Zip", &["zip"]), ("org.x.Other", &[])],
        exempt: NO_EXEMPT,
    };
    let errors = check(
        &claims(&[("org.x.Zip", &["zip"]), ("org.x.Other", &["zip"])]),
        &grants,
    )
    .unwrap_err();
    assert!(
        errors.contains(&RightsError::ClaimedTwice {
            ns: "zip".into(),
            first: "org.x.Zip".into(),
            second: "org.x.Other".into()
        }),
        "{errors:?}"
    );
}

#[test]
fn orphan() {
    let grants = Grants {
        namespaces: &[("org.x.Zip", &["zip"]), ("org.x.Gone", &["gone"])],
        exempt: NO_EXEMPT,
    };
    assert_eq!(
        check(&claims(&[("org.x.Zip", &["zip"])]), &grants),
        Err(vec![RightsError::Orphan {
            app: "org.x.Gone".into()
        }])
    );
}

#[test]
fn granted_twice() {
    let grants = Grants {
        namespaces: &[("org.x.Zip", &["zip"]), ("org.x.Other", &["zip"])],
        exempt: NO_EXEMPT,
    };
    assert_eq!(
        check(
            &claims(&[("org.x.Zip", &["zip"]), ("org.x.Other", &[])]),
            &grants
        ),
        Err(vec![RightsError::GrantedTwice { ns: "zip".into() }])
    );
}

#[test]
fn reserved() {
    // A manifest can't claim the host's namespaces...
    let grants = Grants {
        namespaces: &[("org.x.Zip", &[])],
        exempt: NO_EXEMPT,
    };
    assert_eq!(
        check(&claims(&[("org.x.Zip", &["app"])]), &grants),
        Err(vec![RightsError::Reserved { ns: "app".into() }])
    );
    // ...and the table can't give them.
    let grants = Grants {
        namespaces: &[("org.x.Zip", &["pap"])],
        exempt: NO_EXEMPT,
    };
    assert_eq!(
        check(&claims(&[("org.x.Zip", &[])]), &grants),
        Err(vec![RightsError::Reserved { ns: "pap".into() }])
    );
    // Both at once is one mistake.
    assert_eq!(
        check(&claims(&[("org.x.Zip", &["pap"])]), &grants),
        Err(vec![RightsError::Reserved { ns: "pap".into() }])
    );
    // A namespace starting app_ or pap_ is the host's too: its calls never
    // reach the app.
    let grants = Grants {
        namespaces: &[("org.x.Zip", &["app_store"])],
        exempt: NO_EXEMPT,
    };
    assert_eq!(
        check(&claims(&[("org.x.Zip", &["pap_x"])]), &grants),
        Err(vec![
            RightsError::Reserved { ns: "pap_x".into() },
            RightsError::Reserved {
                ns: "app_store".into()
            },
        ])
    );
    // A word that only begins with the letters is not.
    let grants = Grants {
        namespaces: &[("org.x.Zip", &["apple", "papers"])],
        exempt: NO_EXEMPT,
    };
    assert_eq!(
        check(&claims(&[("org.x.Zip", &["apple", "papers"])]), &grants),
        Ok(())
    );
}

#[test]
fn exempt_has_manifest() {
    let grants = Grants {
        namespaces: &[("org.x.Term", &[])],
        exempt: &[("org.x.Term", "a native window")],
    };
    assert_eq!(check(&[], &grants), Ok(()));
    assert_eq!(
        check(&claims(&[("org.x.Term", &[])]), &grants),
        Err(vec![RightsError::ExemptHasManifest {
            app: "org.x.Term".into()
        }])
    );
}

#[test]
fn every_error_is_listed_and_said_in_words() {
    let grants = Grants {
        namespaces: &[("org.x.Gone", &["gone"]), ("org.x.Term", &[])],
        exempt: &[("org.x.Term", "a native window")],
    };
    let errors = check(
        &claims(&[("org.x.Hello", &["hello"]), ("org.x.Term", &[])]),
        &grants,
    )
    .unwrap_err();
    assert_eq!(errors.len(), 3, "{errors:?}");
    for e in &errors {
        let words = e.to_string();
        assert!(words.contains("org.x."), "{words}");
    }
}

#[test]
fn the_real_table_holds_with_the_real_manifests() {
    let grants = Grants {
        namespaces: pikko_ipc::app_rights::APP_NAMESPACES,
        exempt: pikko_ipc::app_rights::NOT_FRAMEWORK_APPS,
    };
    // The manifests in desktop/apps.
    let manifests = claims(&[
        ("org.pikkoos.Clock", &["clock"]),
        ("org.pikkoos.Mail", &["mail"]),
        ("org.pikkoos.Messages", &["messages"]),
        ("org.pikkoos.Monitor", &["monitor"]),
        ("org.pikkoos.Podcasts", &["podcasts"]),
        ("org.pikkoos.Recorder", &["recorder"]),
        ("org.pikkoos.Weather", &["weather"]),
    ]);
    assert_eq!(check(&manifests, &grants), Ok(()));
    // Every other app it names is exempt; these lines need their folders.
    let orphan = |app: &str| RightsError::Orphan { app: app.into() };
    assert_eq!(
        check(&[], &grants),
        Err(vec![
            orphan("org.pikkoos.Clock"),
            orphan("org.pikkoos.Mail"),
            orphan("org.pikkoos.Messages"),
            orphan("org.pikkoos.Monitor"),
            orphan("org.pikkoos.Podcasts"),
            orphan("org.pikkoos.Recorder"),
            orphan("org.pikkoos.Weather")
        ])
    );
    // A manifest can't take a namespace the table doesn't give it.
    assert_eq!(
        check(
            &claims(&[
                ("org.pikkoos.Clock", &["clock"]),
                ("org.pikkoos.Mail", &["mail"]),
                ("org.pikkoos.Messages", &["messages"]),
                ("org.pikkoos.Monitor", &["monitor", "notes"]),
                ("org.pikkoos.Podcasts", &["podcasts"]),
                ("org.pikkoos.Recorder", &["recorder"]),
                ("org.pikkoos.Weather", &["weather"]),
            ]),
            &grants
        ),
        Err(vec![RightsError::NotGranted {
            app: "org.pikkoos.Monitor".into(),
            ns: "notes".into()
        }])
    );
}
