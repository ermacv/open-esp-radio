# oer-soc-espressif-esp32s31-drivers-radio-session

The ESP32-S31 radio's session: one task of the application's level that owns the
radio's clocks, the PHY, the sensor's use and Wi-Fi's power and clocks, and
answers the port, which runs the MAC on the data's level.

It is a crate of its own because it joins the PHY and the port, and neither
depends on the other. What Wi-Fi's level stands on is its type, `OnPhy`: the clocks reached through the
PHY's guard, which holds its own beside them, and the PHY's words in the MAC's block, which the reset of
that block has written back in one operation with its pulse.

- **The composition** is `parts`: `split` makes of the root's partitions (`RadioParts`) the clocks, the PHY's registers, Wi-Fi's
  partition and the sensor, and `reunite` gives them back whole. `RadioPlaces` is the sum of the places of the PHY and of Wi-Fi.
- **Its life** (`session`) never ends. The PHY is registered when the port asks
  for its MAC. Between two runs RF closes after the policy's idle time, the
  registration stays, and the sensor is off while RF is closed. The PHY goes down
  when an operation of it failed or the run's start failed at the MAC (`Home::NotReady`),
  after the MAC is home, or when the application
  asks the radio back (`Release`), which is looked at between runs.
- **One run** (`Run`, whole in `serve`) is the body of Wi-Fi's level (`WifiOff::on`): RF woken
  when it was closed, a due tracking pass, the MAC's block reset and the MAC lent;
  then the port's channels, RF's closing and waking, the policy's passes and the halted MAC's reset, until
  the MAC is home.
- **A radio that sleeps in its run** has RF closed by the port's word, under the MAC that it made quiet. No pass runs
  then, and the sensor keeps its power: the run goes on. Woken, RF is tuned anew by the port's next question, and a pass that
  fell due meanwhile runs behind that one, for it takes longer than the whole way back.
- **The PHY's part of a power** crosses here: `PhyTargets` gives the port the calibration's targets, and
  the answer to a channel the cap that the PHY puts on it.
- **The link** is the port's (`link` of
  `oer-soc-espressif-esp32s31-drivers-radio-ieee80211`): the port asks five
  questions, each in a place of its own, and the session tells it one thing
  unasked, that a stop is needed.
- **A failure is named** (`NoRadio`, `TuneFailed`, `RfFailed`) and not tried again: whoever
  asked decides on the next. What was observed is in the PHY's record. After a
  failure nothing more is asked of the PHY.
- **Its numbers are the application's** (`Policy`): the tracking's period, the
  shifts of the temperature at which a pass's branches run, and how long RF stays
  open with nobody needing it. `Policy::vendor` has the vendor's.

An image that reads the hardware between the scopes, or between a run's turns,
composes them itself, of `Run` and the PHY's own registration, in `session`'s
order. A turn waits for nothing but what comes next, so the image may wait for
something of its own beside it.

The session's future lies in the place of its task, which awaits it for good:
nothing races it and nothing drops it. Whoever wants the radio back asks for it by
`Release`, behind the port's stop. A port's installation ends and the next begins without
the session's word: the MAC is at home then, and the registration stays.

An application that lets the future go all the same leaves no port waiting for its MAC: a question
that the session had in work goes back to the port, whose start fails, and a session that is run anew
over the same ends of the link answers the next one. What the future owned went with it, `WifiOff`
too.

## Tests

They run the session over the real PHY, Wi-Fi's level and the devices' models on
a journal of register accesses, and compare the journal with the same operations
written out in their order:

```console
cargo test -p oer-soc-espressif-esp32s31-drivers-radio-session
```
