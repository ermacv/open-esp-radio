//! One operation of the product's driver, as the contract asks it.

use embassy_futures::select::{Either, select};
use oer_hil_services_ecc_facts::{self as service, Number, Operate, Operated, Operation, Parity};
use oer_portable_crypto_contracts_engine::curve::{
    self, FieldElement, Kind, LEN, MAP_LEN, Point, Request, Scalar, Step,
};
use oer_portable_time_contracts_clock::Timer as _;
use oer_portable_time_contracts_settle::SettleCounter as _;
use oer_portable_time_embassy::EmbassyClock;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_composition::crypto::{EccEngine, EccStop, RawStatus};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_platform_executor::Executor;

type Engine<'h, 's> = EccEngine<'h, 's, Executor<Esp32s31, 0>>;

/// Who asks: one operation at a time.
struct Asker;

macro_rules! steps {
    ($($name:ident($($field:tt: $type:ty),*) = $kind:ident, $request:ident;)*) => {$(
        struct $name($($type),*);

        impl Step for $name {
            type Kind = curve::$kind;
            type Lent<'a> = ();

            fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, curve::$kind> {
                Request::$request(by, $(&self.$field),*)
            }
        }
    )*};
}

steps! {
    Times(0: Scalar, 1: Point) = Multiply, multiply;
    IsPoint(0: FieldElement, 1: FieldElement) = Check, check;
    Plus(0: Point, 1: Point) = Add, add;
    Mapped(0: [u8; MAP_LEN]) = Map, map;
    Of(0: [u8; LEN], 1: curve::Parity) = Decompress, decompress;
}

/// The octets of `words`, the most significant first; the words have it last.
fn octets<const WORDS: usize, const OCTETS: usize>(words: &[u32; WORDS]) -> [u8; OCTETS] {
    const {
        if WORDS * 4 != OCTETS {
            panic!("a word is four octets");
        }
    };
    let mut octets = [0; OCTETS];
    for (octet, given) in octets
        .iter_mut()
        .zip(words.iter().rev().flat_map(|word| word.to_be_bytes()))
    {
        *octet = given;
    }
    octets
}

fn number(octets: &[u8; LEN]) -> Number {
    let mut number = Number::default();
    let mut octets = octets.iter().rev();
    for word in &mut number {
        *word = octets
            .by_ref()
            .take(4)
            .fold(0, |word, octet| word >> 8 | u32::from(*octet) << 24);
    }
    number
}

fn given(point: &Point) -> service::Point {
    service::Point {
        x: number(point.x().octets()),
        y: number(point.y().octets()),
    }
}

/// `step`'s answer and its cycles, or why there is none.
async fn ask<'s, S: Step<Lent<'s> = ()>>(
    engine: &mut Engine<'_, '_>,
    cycles: CycleCounter,
    step: &'s S,
    let_go: Option<u16>,
) -> Result<(u32, <S::Kind as Kind>::Answer), Operated> {
    let start = cycles.sample();
    let limit = async {
        match let_go {
            Some(micros) => {
                let _passed = EmbassyClock
                    .wait_for(Duration::from_micros(u64::from(micros)))
                    .await;
            }
            None => core::future::pending().await,
        }
    };
    let Either::First(completion) = select(
        engine.start(step.ask((), &Asker).into_operation()).ended(),
        limit,
    )
    .await
    else {
        return Err(Operated::LetGo);
    };
    let taken = cycles.sample().wrapping_sub(start);
    match completion.answer(step) {
        Ok(answer) => Ok((taken, answer)),
        Err(_) => Err(Operated::Stopped(engine.last_stop().map(
            |stop| match stop {
                EccStop::Overdue {
                    status: RawStatus::Clear,
                    ..
                } => service::Stop::Overdue,
                EccStop::Overdue {
                    status: RawStatus::Raised,
                    ..
                } => service::Stop::Untold,
                EccStop::Unsettled => service::Stop::Unsettled,
                EccStop::NoNumber { .. } => service::Stop::NoNumber,
            },
        ))),
    }
}

/// The point of `given`'s coordinates, by the engine.
async fn point(
    engine: &mut Engine<'_, '_>,
    cycles: CycleCounter,
    given: &service::Point,
) -> Result<Point, Operated> {
    let (_, point) = ask(engine, cycles, &is_point(given)?, None).await?;
    point.ok_or(Operated::Refused)
}

fn is_point(given: &service::Point) -> Result<IsPoint, Operated> {
    let coordinate = |number: &Number| FieldElement::new(&octets(number));
    coordinate(&given.x)
        .zip(coordinate(&given.y))
        .map(|(x, y)| IsPoint(x, y))
        .ok_or(Operated::Refused)
}

/// `request` on `engine`, which is on.
pub(crate) async fn run(
    engine: &mut Engine<'_, '_>,
    cycles: CycleCounter,
    request: &Operate,
) -> Operated {
    match answered(engine, cycles, request).await {
        Ok((cycles, point)) => Operated::Ended {
            cycles,
            point: point.as_ref().map(given),
        },
        Err(why) => why,
    }
}

async fn answered(
    engine: &mut Engine<'_, '_>,
    cycles: CycleCounter,
    request: &Operate,
) -> Result<(u32, Option<Point>), Operated> {
    let let_go = request.let_go;
    Ok(match &request.operation {
        Operation::Multiply { k, point: by } => {
            let point = point(engine, cycles, by).await?;
            let scalar = Scalar::new(&octets(k)).ok_or(Operated::Refused)?;
            let (cycles, product) = ask(engine, cycles, &Times(scalar, point), let_go).await?;
            (cycles, Some(product))
        }
        Operation::Check(point) => ask(engine, cycles, &is_point(point)?, let_go).await?,
        Operation::Add { first, second } => {
            let first = point(engine, cycles, first).await?;
            let step = Plus(first, point(engine, cycles, second).await?);
            ask(engine, cycles, &step, let_go).await?
        }
        Operation::Map(value) => {
            let (cycles, point) = ask(engine, cycles, &Mapped(octets(value)), let_go).await?;
            (cycles, Some(point))
        }
        Operation::Decompress { x, parity } => {
            // A number of the parity: its least word is the first.
            let mut of_parity = Number::default();
            let [least, ..] = &mut of_parity;
            *least = match parity {
                Parity::Even => 0,
                Parity::Odd => 1,
            };
            let step = Of(octets(x), curve::Parity::of(&octets(&of_parity)));
            let (cycles, candidate) = ask(engine, cycles, &step, let_go).await?;
            (cycles, candidate.point())
        }
    })
}
