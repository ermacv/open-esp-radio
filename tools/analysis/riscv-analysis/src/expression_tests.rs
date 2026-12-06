//! Expression identity and measured interning complexity.
use super::*;
#[derive(Default)]
struct Meter(u64);
impl RunControl for Meter {
    fn checkpoint(&mut self, units: u64) -> Result<()> {
        self.0 += units;
        Ok(())
    }
}
fn expression(value: u32) -> Expression {
    Expression::Integer {
        op: IntegerOp::Add,
        left: AbstractValue::Expression { id: 0 },
        right: AbstractValue::Constant { value },
    }
}
#[test]
fn full_keys_keep_site_provenance_and_ids_across_growth() {
    let mut c = Meter::default();
    let mut symbols = Symbols::new(2048, &mut c).unwrap();
    let first = expression(0);
    let second = expression(1);
    assert_ne!(first, second);
    assert_eq!(
        symbols.expression(12, first.clone(), &mut c).unwrap(),
        Value::Expr(0)
    );
    assert_eq!(
        symbols.expression(12, second.clone(), &mut c).unwrap(),
        Value::Expr(1)
    );
    assert_eq!(
        symbols.expression(16, first.clone(), &mut c).unwrap(),
        Value::Expr(2)
    );
    for n in 0..2048 {
        assert_eq!(
            symbols
                .expression(20 + n as u64 * 4, expression(n), &mut c)
                .unwrap(),
            Value::Expr(n + 3)
        );
    }
    for (id, site, expr) in [(0, 12, first.clone()), (1, 12, second), (2, 16, first)] {
        assert_eq!(
            symbols.expression(site, expr.clone(), &mut c).unwrap(),
            Value::Expr(id)
        );
        assert_eq!(symbols.records[id as usize], (site, expr));
    }
    drop(symbols);
}
#[test]
fn expression_work_grows_below_threefold_per_doubling() {
    let mut previous = None;
    for count in [512, 1024, 2048] {
        let mut c = Meter::default();
        let mut symbols = Symbols::new(count, &mut c).unwrap();
        for n in 0..count {
            symbols
                .expression(n as u64 * 4, expression(n as u32), &mut c)
                .unwrap();
        }
        if let Some(previous) = previous {
            assert!(c.0 < previous * 3, "{count}: {} / {previous}", c.0);
        }
        eprintln!("expressions={count}, work={}", c.0);
        previous = Some(c.0);
        drop(symbols);
    }
}
#[test]
fn a_refused_lookup_and_the_expression_limit_preserve_a_usable_owner() {
    let mut c = Meter::default();
    let mut symbols = Symbols::new(64, &mut c).unwrap();
    for n in 0..32 {
        symbols.expression(n, expression(n as u32), &mut c).unwrap();
    }
    // Refuse the lookup's charge.
    let mut cancel =
        || -> Result<()> { Err(Error::new(ErrorCode::ResourceLimited, "test cancellation")) };
    assert_eq!(
        symbols
            .expression(128, expression(32), &mut cancel)
            .unwrap_err()
            .code,
        ErrorCode::ResourceLimited
    );
    assert_eq!(symbols.records.len(), 32);
    assert!(
        !symbols.exhausted,
        "a cancellation is not the expression limit"
    );
    assert_eq!(
        symbols.expression(0, expression(0), &mut c).unwrap(),
        Value::Expr(0)
    );
    assert_eq!(
        symbols.expression(128, expression(32), &mut c).unwrap(),
        Value::Expr(32)
    );
    drop(symbols);

    let mut symbols = Symbols::new(64, &mut c).unwrap();
    for n in 0..9 {
        symbols.expression(n, expression(n as u32), &mut c).unwrap();
    }
    symbols.limit = symbols.records.len();
    assert_eq!(
        symbols.expression(8, expression(8), &mut c).unwrap(),
        Value::Expr(8)
    );
    assert_eq!(
        symbols.expression(9, expression(9), &mut c).unwrap(),
        Value::Unknown
    );
    assert!(symbols.exhausted);
    for code in [ErrorCode::ResourceLimited, ErrorCode::Invariant] {
        let expected = code;
        let mut failure = || Err(Error::new(code, "caller failure"));
        assert_eq!(
            symbols
                .expression(10, expression(10), &mut failure)
                .unwrap_err()
                .code,
            expected
        );
    }
    assert_eq!(
        symbols.expression(8, expression(8), &mut c).unwrap(),
        Value::Expr(8)
    );
    assert_eq!(symbols.records.len(), 9);
    drop(symbols);
}
