# Deliberate M1 Ultra Home

Home uses the retained instruction owner and the same document, preparation,
connection and cancellation guards as automatic Distance. A successful Home
invalidates prior Distance and placement; it does not measure a new Distance.
Interrupted automatic Distance may first perform this guarded Home, then read
its actual resulting position. It never reuses pre-home XY or invents a probe
location. A position whose X minus 16.5 mm is outside the bed refuses measurement.

Before motion, require idle runtime, safety key, closed cover, drawer or supported
riser, supported locked 20 W head, and no currently active homing. The exact
source-derived command is PUT `/v1/laser-head/parameter`, params `{}`, data
`{"action":"go_home"}`, with a 30-second command/completion deadline. Send once.
First drain queued notifications using the existing bounded polling convention.
Require correlated success acknowledgement and validated notifications from
`STATUS_CONTROLLER`, ordered `AXIS_HOME_STARTED` then `AXIS_HOME_FINISHED`, then
fresh reset-interruption=false, is_homeing=0 and idle runtime reads. Each final
read has its existing eight-second response budget; no read/motion retry loop is
introduced. Cancellation, ambiguity or failed completion never publishes success.
The source consumer selects nested module/type/info rather than the outer route;
the implementation accepts that token only inside the existing valid
REPORT/NOTIFY request envelope grammar. Requiring the started token is a stricter
local stale-completion guard: a physical firmware that omits it will fail safely rather than publish completion.
The protocol has no attempt token, so this is not cryptographic event correlation.
The pre-send barrier is bounded to eight seconds; command/completion is bounded
to 30 seconds and final readbacks to at most 24 seconds.
No captured physical homing envelope or
physical airflow/motion qualification is claimed.


Studio's interrupted-reset modal requires an explicit button click; it does not
establish automatic homing before every measurement. The requested conditional
automatic recovery is Lasercraft behavior. False reset interruption alone does
not prove that physical homing has happened.

The independent simulator validates its own exact request and safety guards,
acknowledges without completion, and completes after 1,000 virtual milliseconds.
It then publishes the source-consumed completion token and clears its guard.
Its endpoint `(0,0)`, duration, and REPORT `/work/mode` event wrapper are explicit
model policies, not physical measurements. Retiring an unfinished home leaves
reset interrupted. Tests use virtual advancement or deliberately withhold it;
no automated physical motion is authorized.
