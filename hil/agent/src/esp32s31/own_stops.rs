//! The stops that the radio asked for itself, as the host is told of them.

use oer_hil_services_link as told;
use oer_soc_espressif_esp32s31_ieee80211::own_stops::{
    Anomaly, HandlerSaw, LastLost, MacInterruptSeen, MacTxCompletionStatus, Observed, OwnStops,
    PassFailed, TxAnomaly, TxAnomalyRecord,
};

/// What the ESP32-S31's radio tells.
pub struct RadioTells;

impl told::TellsOwnStops for RadioTells {
    type Own = OwnStops;

    /// Each observer's word apart.
    fn told(own: &OwnStops) -> told::OwnStops {
        let Observed {
            handler,
            ring,
            transmit,
            session,
        } = own.last;
        told::OwnStops {
            stops: own.stops,
            handler: handler.map(|HandlerSaw { seen, raw }| told::HandlerSaw {
                causes: [
                    (MacInterruptSeen::FatalAssertion, told::HandlerCause::Fatal),
                    (MacInterruptSeen::Standing, told::HandlerCause::Stands),
                    (MacInterruptSeen::Nothing, told::HandlerCause::Nothing),
                ]
                .map(|(cause, told)| seen.contains(cause).then_some(told)),
                raw,
            }),
            ring: ring.map(|saw| match saw {
                Anomaly::Length { word } => told::RingSaw::Length {
                    octets: word.length(),
                    of: word.size(),
                },
                Anomaly::DoorbellPending => told::RingSaw::Doorbell,
                Anomaly::Last(LastLost::Zero) => told::RingSaw::NoLast,
                Anomaly::Last(LastLost::Elsewhere(at)) => {
                    told::RingSaw::LastOutside { low: at.low() }
                }
                Anomaly::Next(at) => told::RingSaw::NextOutside { low: at.low() },
            }),
            transmit: transmit.map(|TxAnomalyRecord { queue, observed }| told::TransmitSaw {
                queue: queue.to_u8(),
                end: match observed {
                    TxAnomaly::NoEnd => told::ChainEnd::None,
                    TxAnomaly::Completion(read) => match read.status() {
                        MacTxCompletionStatus::Unnamed { status, detail } => {
                            told::ChainEnd::Status {
                                status: status.to_u8(),
                                detail: detail.to_u8(),
                            }
                        }
                        _ => told::ChainEnd::Detail,
                    },
                },
            }),
            session: session.map(|PassFailed { wait }| told::PassFailed {
                site: wait.map(|wait| wait.site as u8),
            }),
        }
    }
}
