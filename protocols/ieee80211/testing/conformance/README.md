# IEEE 802.11 backend conformance

`oer-protocols-ieee80211-testing-conformance`: the shared conformance suite of
the [IEEE 802.11 port contract](../../contracts/lower-mac/README.md). It is a
testing package: a backend takes it as a test dependency, the reference
model (`oer-protocols-ieee80211-testing-model`) as a dev-dependency, and no
product package depends on it (`oer-tools-test-layers`). It takes the port,
the wire formats, the security contract (the key a run installs) and
portable support alone.

A backend's test implements `Harness<L>` for each layout it serves (its
port, a channel, frames landed on the receive ring, the anomalies it can
raise, a MAC held busy, a start, RF or a channel that fails, a start, a move, a sleep or a stop held and released, a
wait by the clock, the air held and released, a role's frame sent on
a category and its chain settled, a transmit buffer lent to a writer and
given back, the chains a category's queue carries,
what the hardware was asked to program and its state, both also by
interface (`interface_record`, `interface_state`), and what the
port's gate was at each retune and opening) and calls each property with an installation's rights
(`Rights`). The suite keeps the rights in its own places and checks the
port's answers against them; it reads no bookkeeping of the port's.

| Property | What it checks |
| --- | --- |
| `every_right_is_in_exactly_one_place` | A run, its data path and its stop hand every right back to the suite's places; a retirement takes them whole |
| `a_second_run_is_as_the_first` | What the hardware programs in a run after a stop equals the first run's, and its state after each stop equals its state before the first start; also after a run in which each anomaly was raised, and after a stop of a MAC that did not go idle |
| `a_stop_ends_everything_on_the_air` | A frame held on the air when the radio stops leaves no chain on its hardware queue and none to settle |
| `the_gates_closing_waits_for_the_air` | While a chain is on the air the closing gate stays closing; once it ended, the poll shuts the place |
| `a_retune_begins_under_a_gate_the_port_shut` | A retune begun once the gate's closing shut the place finds the port's own gate shut, and the run it confirms opens the gate again |
| `a_stop_takes_every_place_in_any_state` | Keys, an agreement and the rule written, the gate open, an anomaly or none: each place rests from the stopped radio and the hardware holds what it held before the start |
| `the_indication_holds_until_the_stop` | An anomaly raises "the port needs a stop" in the facts, with no payload, until the stop is asked; none stands from there to the next start, whatever is seen meanwhile |
| `a_failed_start_answers_its_indication` | An indication that rose between a start and its failure stands no longer, nor any other fact or deadline; the hardware is as before the start, and the next run is as the first |
| `a_stop_begins_from_each_of_its_places` | From a start under way, a running radio, a move under way, each place of a sleep and a move that failed, by the hardware's refusal and by a MAC that does not go idle, the stop leaves the hardware as before the start, and the run behind it is as the first |
| `a_radio_sleeps_and_wakes_as_it_was` | RF is closed under a shut gate and woken, three times: a frame goes over the gate that each waking opens, and behind each sleep but the first the hardware holds what it held before |
| `the_hardware_holds_what_it_is_given` | Another peer, key, Key ID, TID or starting number is another state of the hardware, and the same value the same one; the window of an agreement is not asked |
| `a_round_is_handed_what_a_rule_admits` | With no rule a round is handed nothing; a member of a BSS its own frames, its BSS's group's and beacons, and nothing of a stranger's; outside a BSS a station gets every beacon and Probe Response, and no more |
| `the_ring_holds_no_more_than_the_port_says` | With units landing past it, no more than `ReceivePort::RING` are handed afterwards |
| `a_run_hands_nothing_of_the_last_ones` | Units in the ring and a frame that ran as the radio stopped are gone; the next run hands what landed in it, and every place is free |
| `what_rises_asks_whoever_polled_last_to_run` | The task that polled the quiet facts last is asked to run as a unit lands, a lent unit comes home, a chain ends and each anomaly is seen; the fact stands when it asks, and a poll by itself asks nobody |
| `a_start_a_move_and_a_stop_ask_before_they_go_on` | Each answers "not yet" while the hardware holds it and asks nobody meanwhile; as the hardware ends, the task that polled is asked to run and the next poll goes on |
| `a_deadline_ends_as_it_comes` | Polled at the instant it names, the port says a fact, or names a later one, or none; a poll before it moves it no nearer |
| `what_an_anomaly_leaves_is_given_or_quiet` | Units in the ring and ended chains stand as each anomaly is seen: while a fact stands its call gives something, then both are quiet and the indication stands alone, also behind every other anomaly, and a round is given nothing and asks for no other |
| `a_unit_that_found_no_free_place_is_told_behind_the_round` | A unit that lands while no place is free is told once a round gave places back, also where it took nothing |
| `the_receive_fact_stands_while_a_round_has_work` | The receive fact is a level: it stands while a unit lies before the rounds and a place is free, after a round that asked for another one too; a lent unit that comes home while nobody waits for it raises nothing, and the next round takes it |
| `a_loan_that_frees_the_only_place_is_told` | With no staging place free, a lent unit that comes home raises the receive fact until a round took it |
| `a_ring_that_stands_goes_on_as_a_loan_comes_home` | With every place lent and the ring full behind them, each loan that comes home has a round that is handed the next unit |
| `a_ring_that_stands_for_a_joined_unit_goes_on_as_a_loan_comes_home` | With each of the few places for joined units out, the next asks for no round until one is home, and then has one. A round says that the ring stands, for as long as it does |
| `a_loan_that_nobody_waits_for_asks_nobody` | A lent unit that comes home while a place is free and nothing lies before the rounds asks nobody to run |
| `a_loan_that_a_stop_waits_for_is_told` | Behind a stop each lent unit that comes home asks the task to run and raises the receive fact, and the memory is home with the last |
| `the_transmit_fact_stands_until_the_settlement` | The transmit fact is a level: quiet while a chain is on the air, it stands from its end to its settlement |
| `a_unit_is_in_one_place` | A unit taken in a round stays in its place, named by its handle; one not taken goes back at the close and its place takes another; a lent one comes home when the network drops it, and then every place is free |
| `a_frame_of_several_buffers_is_handed_joined` | A frame over several of the ring's buffers is handed joined, whole and in its turn; with each of the few places for such units taken the next stays in the ring with all that is behind it, and comes as one is given back |
| `the_last_joined_unit_is_not_for_the_network` | Of the few places for such units all but one can be lent to the network; the last is its taker's over many rounds, and the controller may be lent it; a lent one comes home as any loan and gives its place to the next; one that is out keeps the memory out |
| `what_lands_is_handed_as_it_landed` | A data frame, a management frame and a BlockAckReq of three lengths are handed in the ring's order, each with its own octets and head; a unit that is taken keeps its octets while the ring goes round behind it |
| `a_buffer_being_written_keeps_the_memory_out` | A transmit buffer lent in a run stays its writer's past the radio's stop, which waits for none; the memory is home once it came back. A block keeps nothing out: it is its holder's |
| `a_sealed_frame_is_not_said_to_be_verified` | A protected frame that the port did not open, of data or of management, has no evidence of a key, also while another peer's key is there |
| `a_frame_without_a_key_is_its_header_alone` | Sealed Data to an access point's own address whose key the port lacks is handed as its header without an octet where the rule asks for it, never so by another rule, and not at all to another address |
| `a_unit_says_whether_its_key_is_still_there` | A frame that began before its key was replaced, or lay in the ring meanwhile, is told as verified under an earlier key; one that began after the write under the present one; after a removal alone, an earlier key's; a group key put in under the ID it had is the same |
| `a_dropped_unit_keeps_its_place_until_the_stop` | A taken unit whose owner is dropped brings its buffer home by itself; its place is the stop's to free |
| `a_round_services_the_ring_once` | A round services the ring once and hands what that service staged |
| `an_unclassifiable_frame_goes_back_at_its_staging` | A unit that is no data, management or control frame is counted and returned to the ring, and keeps no place; the round hands the others |
| `a_clients_key_goes_alone` | On an access point of two clients each client's key is installed in its own place; the first's removal leaves the second's alone |
| `the_receive_rule_is_a_right` | The station's rule is set with its address and with what is done with protected frames, each changed (another rule is another state of the hardware), and ended, each end giving the right back and the hardware as before it |
| `one_stops_while_the_other_runs` | A station and an access point together: the station is taken down, its rule first, to its whole bundle while the access point's frame goes and ends acknowledged; set up again, the station asks the hardware for what it asked first; the access point's TSF is stopped and started again, its zero never earlier than the last one's, and the access point taken down holds nothing in the hardware |

The transmit side's cases (module `transmit`) run over any port of
`TxPort` through `TxHarness` (its port, a single's and an
aggregate's publication, the hardware queue of a category, the air held,
answered or acknowledging a set, what went on the air, the chains a
hardware queue carries, and the port's stop); their records are the
suite's (`Record`: a tag and the attempts settlements wrote).
`every_case` runs them all, each on the port as the last left it. The
model port runs them, and the transmit book runs them over its device's
model, with one hardware queue an access category and with one for all. The
ESP32-S31's driver runs them over the book and its own device, on the journal of
register accesses.

| Case | What it checks |
| --- | --- |
| `a_frame_goes_as_it_was_laid` | A frame goes on the air with the bytes its writer wrote, a single of the head's record; its settlement asks it once and it leaves its queue |
| `a_lending_refuses_without_a_buffer` | The port lays as many frames as it has buffers; the next lending is refused; a settlement frees the buffers |
| `a_buffer_lent_comes_back_once` | A buffer lent counts for its queue, and among those that are out, until it is laid, given back unused or its frame refused; a queue's order is that of its lays; with every buffer out none is lent, and one that came back is |
| `a_disowned_buffer_is_nobodys` | A queue's buffers are disowned and another's are not; the queue has nothing lent and is lent others; a disowned one counts among those that are out, is laid nowhere and is free as it comes back; a stop changes nothing of a buffer that is lent |
| `a_publication_asks_the_head_then_each_next` | An aggregate asks the head's record, then each next in order while it joins, and nobody behind the first that does not; a declined head sends nothing; an empty queue asks nothing |
| `a_busy_queue_gives_nothing` | While a category's chain is on the air its publication answers busy; another hardware queue publishes; a hardware queue carries one chain; a withdrawal takes the frames behind the chain, whose own stay |
| `each_ended_chain_settles_once` | Chains of two categories end; each settles once, naming its category and asking its own frame |
| `two_chains_out_each_settle_with_their_own_plan` | A single and an aggregate go on two hardware queues and end in the other order; each settles with the category and the publication it went with |
| `a_kept_frame_stays_at_the_front_as_rewritten` | A frame a settlement keeps stays at its queue's front, ahead of a frame laid after, with its settlement's rewrite and nothing else changed |
| `a_withdrawal_takes_the_oldest_that_waits` | The frame at the queue's front comes back by its record; the others stay in their order; an empty queue gives none |
| `a_rewrite_lends_each_frame_that_waits_whatever_is_on_the_air` | A queue's frames behind its chain are lent oldest first with their records, of the length laid, and go as written; the chain's own are not lent; another queue's chain on the same hardware queue changes nothing Its record is lent itself and no copy: what is written into it comes back at the settlement. |
| `a_chain_is_of_one_seal` | The first frame of another seal than the head's ends the chain and nobody is asked of it; the key is asked of a sealed chain alone, once, of its head A sealed chain goes under the key it is told, as the hardware names it. |
| `a_block_is_lent_for_no_queue_and_laid_in_one` | A block is a whole buffer without a front, counts for no queue and among no rooms, and is not disowned; laid, it is its queue's last frame, as it was encoded and numbered; refused or unused, it is free |
| `a_single_that_asks_for_a_block_ack_is_told_it` | A single that solicits a BlockAck ends with the window and the bits of the answer; without one it is not delivered |
| `a_frame_that_solicits_nothing_ends_as_delivered` | A frame that solicits no response ends as delivered and unsolicited whatever the air answers; one that solicits an ACK and has none does not |
| `a_read_counts_the_frames_and_names_the_air` | A queue's read counts its frames and the frames of its chain out, none when the chain out is another category's, and names its hardware queue's air: free, or out until the chain is settled; it changes nothing |
| `a_stop_ends_the_air_and_drops_nothing` | After the stop the chain on the air has ended as aborted and settles once; every frame rests where it lay until it is withdrawn |
| `an_unanswered_chain_acknowledges_nothing` | A chain the air does not answer settles with no frame acknowledged |

**Every case has a fault that it fails on.** The reference model switches faults of the
modelled hardware on (`Fault`), and beside the test that a case passes stands the one in
which it fails, with the words it fails with. A case that no fault fails holds nothing.

A round is handed what the station's rule admits, so a receive case sets the rule before
a frame lands.

The suite adds no executor. A start, a move, a stop and a closing are polled a
bounded number of times, the clock going on between the polls of the first three, and
one that does not end fails the property that met it.
Behind each "not yet" of the first three the task was asked to run before it polls again.

Whether a task was asked to run is the harness's to say (`task`, `asked`): of a port
that keeps a waker by the wakes of the last one, of a port whose task is a level's by the pends
of its line. The request is the port's own code's. A harness that makes one itself checks nothing.
