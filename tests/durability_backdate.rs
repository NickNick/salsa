#![cfg(feature = "inventory")]

//! A value that becomes less durable without changing is backdated, and its readers take over the
//! lower durability.

mod common;
use common::LogDatabase;
use salsa::{Database, Durability, Setter};

#[salsa::input]
struct N {
    #[returns(copy)]
    value: u32,
}

#[salsa::tracked(returns(copy))]
fn halved(db: &dyn LogDatabase, n: N) -> u32 {
    db.push_log(format!("halved({:?})", n.value(db)));
    n.value(db) / 2
}

#[salsa::tracked(returns(copy))]
fn reader(db: &dyn LogDatabase, n: N) -> u32 {
    db.push_log("reader".to_string());
    halved(db, n) + 1
}

#[salsa::tracked(returns(copy))]
fn outer(db: &dyn LogDatabase, n: N) -> u32 {
    db.push_log("outer".to_string());
    reader(db, n) + 1
}

#[test]
fn a_drop_without_a_change_runs_no_reader_and_later_changes_reach_them() {
    let mut db = common::LoggerDatabase::default();
    let n = N::builder(10).value_durability(Durability::HIGH).new(&db);
    assert_eq!(outer(&db, n), 7);
    db.assert_logs(expect_test::expect![[r#"
        [
            "outer",
            "reader",
            "halved(10)",
        ]"#]]);

    n.set_value(&mut db).with_durability(Durability::LOW).to(11);
    assert_eq!(outer(&db, n), 7);
    db.assert_logs(expect_test::expect![[r#"
        [
            "halved(11)",
        ]"#]]);

    n.set_value(&mut db).to(20);
    assert_eq!(outer(&db, n), 12);
}

#[test]
fn a_reader_not_asked_in_the_revision_of_the_drop_sees_later_changes() {
    let mut db = common::LoggerDatabase::default();
    let n = N::builder(10).value_durability(Durability::HIGH).new(&db);
    assert_eq!(outer(&db, n), 7);
    n.set_value(&mut db).with_durability(Durability::LOW).to(11);
    assert_eq!(halved(&db, n), 5);
    db.synthetic_write(Durability::LOW);
    assert_eq!(reader(&db, n), 6);
    n.set_value(&mut db).to(20);
    assert_eq!(outer(&db, n), 12);
}

#[salsa::tracked]
struct Made<'db> {
    #[tracked]
    #[returns(copy)]
    half: u32,
    #[tracked]
    #[returns(copy)]
    other: u32,
}

#[salsa::tracked(returns(copy))]
fn read_made<'db>(db: &'db dyn LogDatabase, made: Made<'db>) -> u32 {
    db.push_log("read_made".to_string());
    made.half(db)
}

/// Reads its struct through another query before it returns.
#[salsa::tracked(returns(copy))]
fn make<'db>(db: &'db dyn LogDatabase, n: N, m: N) -> (Made<'db>, u32) {
    let made = Made::new(db, halved(db, n), 1);
    let read = read_made(db, made);
    (made, read + halved(db, m))
}

#[salsa::tracked(returns(copy))]
fn read_other(db: &dyn LogDatabase, n: N, m: N) -> u32 {
    let (made, _) = make(db, n, m);
    made.half(db) + made.other(db)
}

#[test]
fn a_tracked_struct_takes_over_the_lower_durability() {
    let mut db = common::LoggerDatabase::default();
    let n = N::builder(10).value_durability(Durability::HIGH).new(&db);
    let m = N::builder(4).value_durability(Durability::HIGH).new(&db);
    assert_eq!((read_other(&db, n, m), make(&db, n, m).1), (6, 7));
    for (input, value) in [(n, 11), (m, 5)] {
        input
            .set_value(&mut db)
            .with_durability(Durability::LOW)
            .to(value);
        assert_eq!((read_other(&db, n, m), make(&db, n, m).1), (6, 7));
    }
    n.set_value(&mut db).to(20);
    assert_eq!((read_other(&db, n, m), make(&db, n, m).1), (11, 12));
}

/// Makes its struct from `n` before it reads `m`.
#[salsa::tracked(returns(copy))]
fn made_before<'db>(db: &'db dyn LogDatabase, n: N, m: N) -> (Made<'db>, u32) {
    let made = Made::new(db, halved(db, n), 1);
    (made, m.value(db))
}

#[salsa::tracked(returns(copy))]
fn read_before(db: &dyn LogDatabase, n: N, m: N) -> u32 {
    read_made(db, made_before(db, n, m).0)
}

#[test]
fn a_tracked_struct_more_durable_than_its_query_takes_over_the_lower_durability() {
    let mut db = common::LoggerDatabase::default();
    let n = N::builder(10).value_durability(Durability::HIGH).new(&db);
    let m = N::new(&db, 1);
    assert_eq!(read_before(&db, n, m), 5);
    n.set_value(&mut db).with_durability(Durability::LOW).to(11);
    assert_eq!(read_before(&db, n, m), 5);
    n.set_value(&mut db).to(20);
    assert_eq!(read_before(&db, n, m), 10);
}

#[salsa::tracked(specify, returns(copy))]
fn tag<'db>(db: &'db dyn LogDatabase, made: Made<'db>) -> u32 {
    made.other(db) % 3
}

#[salsa::tracked(returns(copy))]
fn read_tag<'db>(db: &'db dyn LogDatabase, made: Made<'db>) -> u32 {
    tag(db, made) / 2
}

#[salsa::tracked(returns(copy))]
fn node(db: &dyn LogDatabase, all: All, i: usize) -> u32 {
    let inputs = all.inputs(db);
    if i < inputs.len() {
        return inputs[i].value(db) / 3;
    }
    // Each reads two earlier ones, the second only where the first is odd.
    let a = node(db, all, (i * 7) % i);
    let first = node(db, all, i - 1 - i % 3);
    if (a + first) % 2 == 1 {
        let made = Made::new(db, first / 2, a);
        read_made(db, made) + node(db, all, i / 2) / 2
    } else {
        let made = made_by(db, all, i - 1);
        first / 2 + made.other(db) + read_made(db, made) + read_tag(db, made)
    }
}

#[salsa::tracked(returns(copy))]
fn made_by<'db>(db: &'db dyn LogDatabase, all: All, i: usize) -> Made<'db> {
    let early = node(db, all, i / 2);
    let made = Made::new(db, early, i as u32);
    let read = read_made(db, made);
    let returned = Made::new(db, read, early / 2);
    tag::specify(db, returned, early % 5);
    let late = node(db, all, i / 3);
    if late % 2 == 1 { returned } else { made }
}

#[salsa::input]
struct All {
    #[returns(ref)]
    inputs: Vec<N>,
}

/// Every answer after each of many random writes is that of a database computing it anew.
#[test]
fn random_writes_answer_as_a_fresh_database() {
    const INPUTS: usize = 6;
    const NODES: usize = 40;
    let levels = [Durability::LOW, Durability::MEDIUM, Durability::HIGH];
    for seed in 0..400u64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % below
        };
        let mut db = common::LoggerDatabase::default();
        let mut values = [0u32; INPUTS];
        let inputs: Vec<N> = (0..INPUTS)
            .map(|_| N::builder(0).value_durability(levels[random(3)]).new(&db))
            .collect();
        let all = All::builder(inputs.clone())
            .inputs_durability(Durability::HIGH)
            .new(&db);
        for step in 0..60 {
            let at = random(INPUTS);
            values[at] = random(12) as u32;
            let setter = inputs[at].set_value(&mut db);
            if random(2) == 0 {
                setter.with_durability(levels[random(3)]).to(values[at]);
            } else {
                setter.to(values[at]);
            }
            let fresh = common::LoggerDatabase::default();
            let anew = All::new(&fresh, values.iter().map(|v| N::new(&fresh, *v)).collect());
            // Only some are asked in a revision, so others are verified across several.
            for _ in 0..random(5) {
                let i = random(NODES);
                assert_eq!(
                    node(&db, all, i),
                    node(&fresh, anew, i),
                    "seed {seed}, step {step}, node {i}"
                );
            }
        }
    }
}
