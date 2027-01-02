# oer-protocols-network-mdns-core

Multicast DNS (RFC 6762) and its services (RFC 6763) without input and output: a host has a name and services in its
local network, `lamp.local` and `Lamp` among the pages that a browser lists. `Responder` is the machine, over the messages of
`oer-protocols-network-wire`. It knows no socket and no clock. Who runs it gives it each message with who sent it, whether it came
to the group or to us alone, and the time; it writes what goes, and says when it has something to do next.

| Call | What it does |
| --- | --- |
| `place` | makes it where it stays, of what the program wants to be found by (`Found`) and a seed for its chances |
| `here` | says where the host is, and that it is nowhere; each time all names are asked for anew |
| `step` | does what is due: a message for the group, until there is none |
| `input` | takes a message, and may write an answer to its sender alone |
| `deadline` | when `step` has something to do |
| `host`, `service`, `changes` | the names as they are now, whether they are ours, and a count that moves with both |
| `end`, `is_over` | takes back what was told, and then is silent for good |

## A name

Each name is claimed by itself, the host's and each service's (RFC 6762, 8 and 9):

| State | Until |
| --- | --- |
| asked for, three times 250 ms apart behind a wait by chance | nobody said that he has it |
| found | the host's name is ours too: the services' records say it |
| told, and told again a second later | |
| stands | another tells it with other data: it is asked for again |

Somebody has it: the next name is asked for five seconds later, which the standard gives a simple device. `lamp` becomes
`lamp-2` and `Lamp` becomes `Lamp (2)`, and a name that has a number goes on from it. So a program that kept its last name gives that,
and begins with it. The numbers go round behind 9999, and there is always a next name. A name that is too long for its number is cut, by
whole letters.

Two ask at one time: whose data is the later has the name, and the other asks again a second later (8.2).

## An answer

Each record remembers when the group had it last and when it is owed next. However many ask, it goes to the group once a second
(6), and no memory is taken for one who asks.

| The question | Its answer |
| --- | --- |
| for a record of ours alone | at once |
| for one that others may have too, or of several | behind 20 to 120 ms by chance; 400 to 500 where more of what the asker knows follows |
| by who knows the answer, for half of its life at the least | none |
| that takes an answer alone, or came to us alone | to the asker, if the group had the record within a quarter of its life, and to the group else |
| from another port than 5353 | to the asker, as of a server of DNS |
| of one who wants a name of ours | at once, and not more often than each 250 ms |
| for a kind that our name has not | that it has not (6.1) |

Beside an answer stands what its asker is likely to ask next (RFC 6763, 12). What came to us alone from another network is not read, and who asks
from another port and another network gets no answer, or whoever is on the link could have us send to any address.

Two departures, marked at `Responder::answers`: that one, from a MUST (6.7), and what goes to one asker alone does not wait by
chance, a recommendation.

## What a message costs

Each message is read once, whatever it asks, and its names are compared by what they come to (`Sought`), so that most are told
apart by one number. Three bounds hold the dearest below a millisecond of a hart at 320 MHz, some 281 000 instructions:

- The names of one message are walked for 1 024 octets and four times its length, which a list of sixty services does not reach,
  or it is no message.
- As many questions for our names, and records of those that are ours alone, are read as we have records. The names of a kind of
  services are many hosts', so their records are read all.
- A record that comes to the number of ours and is another was made so, and the message is read no further.

`cargo passes --case mdns` counts such messages.

## Who looks for others

`Finder` asks where a host is, which services of a kind there are, and where one of them is: one question at a time, whose `Notes`
have what is asked and what was found. Nothing is kept behind it.

| | |
| --- | --- |
| A question goes | after 20 to 120 ms, a second later and two seconds later, and its last has a second for the answers (5.2). Another's of the same counts for ours, where he knows no more than we do (7.3) |
| A host | is found by the first message that says an address of it, and is not by one that says that it has none |
| A service | has a place, texts and its host's address, from one message or several. An address that did not come with the place is asked for by a series of its own. A host that is not of `.local` has its name and no address: a server of DNS is asked for that |
| A list | has 7 to 18 names, as its owner has room: the first stay, and it says whether there were more. Those in it stand beside the question as what we know; who is past it answers each time, three times at the most |
| Names that come to one number | are compared in whole, each of the list with one of a message: two that differ are two |

It hears the messages in the responder's one pass over each (`Listens`), and a full list adds some 15 000 instructions to the
dearest of those. One departure, a SHOULD NOT: what is taken back leaves the list at once and not a second later (10.1).

**It proves nothing.** Who is in the network can say that he is `lamp.local`, and whom a browser believes is not decided here. Who
must know whom he talks to has TLS.
