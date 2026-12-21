# Consuming a report queue

A report queue holds what an app's users reported. A **consumer** is a
named worker of a queue. It is offered every open report when its mode is
`auto`, and only the reports a person sends to it ("Send to" on a report)
when its mode is `manual`. Consuming a queue means taking each report the
consumer is offered to one of three ends: a fix proposed, one question
asked of the reporter, or the report let go with what was found.

You route, and nothing else. Clax claims each report and keeps the claim,
a worker does the work, and Clax posts what the worker decided. This
thread stays free for your person.

The `clax` skill's rules hold here too: how a comment or a claim reaches
you, and "Working beside other agents and people".
