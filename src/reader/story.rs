use super::{brief::Format, manifest::Origin, places::Side, request::Request};
use std::path::Path;

pub(super) const HTML: &str = r##"<article>
<header>
  <h1>Every fifth line now says how high it is</h1>
  <p class="standfirst">A contour map is only as good as your guess about which line you are standing on. Three commits take the guessing out of Atlas, and the rule that does it fits on one line.</p>
  <dl class="facts">
    <dt>What changes</dt><dd>Labels on contours</dd>
    <dt>A label every</dt><dd>100 m</dd>
    <dt>Lines stay</dt><dd>20 m apart</dd>
    <dt>Heights are in</dt><dd>Metres</dd>
  </dl>
</header>

<p class="intro">Open a sheet with a 230 m hill on it. Before these changes it was drawn as eleven identical lines. Now two of them speak up: one says 100 m, the other 200 m.</p>
<p>The commit that adds them gives the reason plainly:</p>
<blockquote><p>A sheet with many lines is hard to read, because nothing says how high any of them is.<cite source="@labels#L3-L4"></cite></p></blockquote>
<p>The spacing of the lines is left alone. Only the labels are new.<cite source="@labels#L6"></cite> Three ideas are worth your time:</p>
<ul>
  <li>a rule that picks the lines,</li>
  <li>a test that holds the rule in place, and</li>
  <li>a guide that explains the result to somebody with a map in their hand.</li>
</ul>

<section>
  <h2>Which contours get a label?</h2>
  <p class="intro">Contours are counted upwards from sea level, and every fifth one is labelled.</p>
  <p>The count is the whole trick. Line 1 is at 20 m, line 2 at 40 m, and so on. When the number of a line divides by five, that line is given a text with its height. Otherwise it is given nothing.<cite source="@contours#L16-L20"></cite></p>
  <aside class="key-idea">
    <p>The rule looks at a line’s <strong>number</strong>, never at its height. Change the spacing and the labels move with it.<cite source="@contours#L3-L4"></cite></p>
  </aside>
  <p>Two constants hold all the policy:<cite source="@contours#L3-L4"></cite></p>
  <dl>
    <dt><code>SPACING_METRES</code></dt><dd>How far apart two lines are, which is 20 m.</dd>
    <dt><code>LABEL_EVERY</code></dt><dd>How many lines to count before the next label, which is five.</dd>
  </dl>
  <p>Multiply them and you have the distance between labels, 100 m today. The rule itself never mentions 100.</p>

  <figure class="compare">
    <div>
      <h4>Before</h4>
      <pre data-source="@contours-before#L9-L12"></pre>
    </div>
    <div>
      <h4>After</h4>
      <pre data-source="@contours#L11-L20"></pre>
    </div>
    <figcaption>The line that used to build a contour on the spot now hands its number to a function of its own.</figcaption>
  </figure>

  <aside class="worked-example">
    <h3>Follow a 230 m peak through the code</h3>
    <ol class="steps">
      <li>The highest point is divided by the spacing: 230 ÷ 20 is 11.5. The fraction is dropped, so eleven lines are drawn.<cite source="@contours#L12"></cite></li>
      <li>Lines 1 to 4 do not divide by five. They are drawn without a word.</li>
      <li>Line 5 does. Its height is 5 × 20, and its label reads <code>100 m</code>.<cite source="@contours#L17-L18"></cite></li>
      <li>Line 10 is the next, at <code>200 m</code>. Line 15 would be too, but this hill ends at line 11.</li>
    </ol>
  </aside>

  <h3>Why metres had to come first</h3>
  <p>A label is a promise about units. Atlas now turns the surveyed feet into metres as a tile is made, and only after that does it start printing heights. The second commit makes the link itself: labels use metres because the tiles do.<cite source="@labels#L11"></cite></p>
  <figure>
    <pre data-source="@tiles#L10-L13"></pre>
    <figcaption>Every height is converted once, on its way in.</figcaption>
  </figure>
</section>

<section>
  <h2>What is tested, and what is only likely</h2>
  <p class="intro">The happy path is pinned down by a test. The sea floor is not.</p>
  <div class="columns">
    <div>
      <h3>Tested</h3>
      <p>A peak of 230 m must come back with exactly two labels, <code>100 m</code> and <code>200 m</code>, in that order.<cite source="@test#L9-L14"></cite></p>
      <p>An older test still checks that a hill of 85 m has four lines, so the spacing cannot drift unnoticed.<cite source="@test#L5-L7"></cite></p>
    </div>
    <div>
      <h3>Not tested</h3>
      <p>No test looks at a tile below sea level, at a tile without any heights, or at a hill of exactly 100 m.</p>
      <p>The last one matters most. It is where a label first appears, and where an off-by-one would hide.</p>
    </div>
  </div>
  <p>So what happens under the sea? The code can be read, even though no test asks it.</p>
  <aside class="inference">
    <p>A tile whose highest point is −30 m probably has <strong>no contours at all</strong>. The division gives −1.5, and turning a negative number into a count gives zero in Rust.<cite source="@contours#L12-L13"></cite></p>
  </aside>
  <p>Put −30 into the first line of the function, and this is what is left of it:</p>
  <figure>
    <pre><code class="language-rust">let count = (-30.0_f32 / 20.0) as usize;
assert_eq!(count, 0);</code></pre>
    <figcaption>A sketch, not a line of the project.</figcaption>
  </figure>
  <p>That is a reading of the code and not something anybody wrote down. If Atlas is ever meant to draw a lake bed, this is the line to start from.</p>
  <aside class="gap">
    <p>Nothing in these commits says whether negative elevations were considered. The messages talk about hills.</p>
  </aside>
</section>

<section>
  <h2>The map explains itself</h2>
  <p class="intro">The last commit is for the people who never read the code.</p>
  <p>Walkers had asked what the bold lines mean,<cite source="@said#L3"></cite> so the guide now tells them: heights are in metres, lines are 20 m apart, and every fifth line carries a label.<cite source="@guide#L7-L8"></cite></p>
  <aside class="pull-quote"><p>Lines join places of the same height.<cite source="@guide#L7"></cite></p></aside>
  <figure>
    <table>
      <tr><th>On the sheet</th><th>In the code</th><th>In the guide</th></tr>
      <tr><td>A thin line</td><td>A step that does not divide by five</td><td>thin, 20 m, no label</td></tr>
      <tr><td>A line with a number</td><td>A step that does</td><td>bold, 100 m, with a label</td></tr>
    </table>
    <figcaption>One rule, told three times.<cite source="@guide#L10-L13"></cite></figcaption>
  </figure>
  <p>Two things in that table only look like one. The guide promises a <em>bold</em> line, while the code only ever adds a <em>label</em>. Whatever draws the line heavier is not part of these changes.<cite source="@contours#L6-L9"></cite></p>
  <p>If you read one thing after this, read the guide itself. It is short, and it is what the walkers will see.<cite source="@guide#L1-L8"></cite></p>
</section>
</article>
"##;

pub(super) const OTHER: &str = r##"<article>
<header>
  <h1>Two small numbers decide what a walker reads</h1>
  <p class="standfirst">One says how far apart the contours are. The other says how often one of them speaks. Neither existed under its present name before these three commits.</p>
</header>

<p class="intro">A sheet of Atlas used to count in twenties of nothing in particular. Now the twenties are metres, and every hundred metres is written on the map.</p>

<section>
  <p class="kicker">Units</p>
  <h2>Twenty of what?</h2>
  <p>The old spacing was simply 20, and the old test asked for a line every twenty without saying of what. The new constant carries its unit in its name.<cite source="@contours#L3"></cite></p>
  <div class="compare">
    <div>
      <h4>Before</h4>
      <pre data-source="@contours-before#L3-L7"></pre>
    </div>
    <div>
      <h4>After</h4>
      <pre data-source="@contours#L3-L9"></pre>
    </div>
  </div>
  <p>A name cannot convert anything by itself, so the surveyed feet are turned into metres where a tile is made.<cite source="@tiles#L11"></cite> Everything after that point can trust the name.</p>
  <hr>
  <p>There is a price. Whoever builds a tile by hand, as the tests do, has to know that its heights are metres already.<cite source="@test#L5"></cite></p>
</section>

<section>
  <p class="kicker">The labels</p>
  <h2>Who notices the fifth line?</h2>
  <p class="intro">Three people meet the same rule in three places.</p>
  <div class="columns">
    <div>
      <h3>The walker</h3>
      <p>Finds a number on every fifth line and can stop counting.<cite source="@guide#L7-L8"></cite></p>
    </div>
    <div>
      <h3>The developer</h3>
      <p>Finds the five in one constant, next to the spacing.<cite source="@contours#L4"></cite></p>
    </div>
    <div>
      <h3>The tester</h3>
      <p>Finds two labels on a peak of 230 m, and no third.<cite source="@test#L13"></cite></p>
    </div>
  </div>
</section>

<section>
  <p class="kicker">In order</p>
  <h2>Why it took three commits</h2>
  <p>Each one leans on the one before it, and each can be read alone:</p>
  <ol>
    <li>The tiles switch to metres.</li>
    <li>The contours use those metres for their labels.<cite source="@labels#L11"></cite></li>
    <li>The guide answers the walkers who had asked.<cite source="@said#L3"></cite></li>
  </ol>
  <aside class="gap"><p>Nothing here says whether sheets that were printed before the change are still in use.</p></aside>
</section>
</article>
"##;

const MARKDOWN: &str = r##"# Every fifth line now says how high it is

A contour map is only as good as your guess about which line you are standing on. Three commits take the guessing out of Atlas, and the rule that does it fits on one line.

- **What changes:** labels on contours
- **A label every:** 100 m
- **Lines stay:** 20 m apart
- **Heights are in:** metres

Open a sheet with a 230 m hill on it. Before these changes it was drawn as eleven identical lines. Now two of them speak up: one says 100 m, the other 200 m.

The commit that adds them gives the reason plainly. A sheet with many lines is hard to read when [nothing says how high any of them is](source:@labels#L3-L4). The spacing of the lines is left alone. [Only the labels are new](source:@labels#L6).

## Which contours get a label?

Contours are counted upwards from sea level, and every fifth one is labelled.

Line 1 is at 20 m, line 2 at 40 m, and so on. When the number of a line divides by five, that line [is given a text with its height](source:@contours#L16-L20). Otherwise it is given nothing.

> [!NOTE]
> **Key idea.** The rule looks at a line’s number, never at its height. [Change the spacing](source:@contours#L3-L4) and the labels move with it.

### Follow a 230 m peak through the code

1. The highest point is divided by the spacing. 230 ÷ 20 is 11.5, the fraction is dropped, and [eleven lines are drawn](source:@contours#L12).
2. Lines 1 to 4 do not divide by five. They are drawn without a word.
3. Line 5 does. Its height is 5 × 20, and [its label reads `100 m`](source:@contours#L17-L18).
4. Line 10 is the next, at `200 m`. This hill ends at line 11.

```rust
let label = (step % LABEL_EVERY == 0).then(|| format!("{metres} m"));
```

### Why metres had to come first

A label is a promise about units. Atlas now [turns the surveyed feet into metres](source:@tiles#L10-L13) as a tile is made, and only after that does it start printing heights. The second commit makes the link itself: [labels use metres because the tiles do](source:@labels#L11).

## What is tested, and what is only likely

The happy path is pinned down by a test. The sea floor is not.

| Case | What it gives | How we know |
| --- | --- | --- |
| A peak of 230 m | Two labels, 100 m and 200 m | [Tested](source:@test#L9-L14) |
| A hill of 85 m | Four lines | [Tested](source:@test#L5-L7) |
| A tile at −30 m | No lines | Read from the code |

**Inference.** A tile whose highest point is −30 m probably has no contours at all. The division gives −1.5, and [turning a negative number into a count](source:@contours#L12-L13) gives zero in Rust.

**Gap in the evidence.** Nothing in these commits says whether negative elevations were considered. The messages talk about hills.

## The map explains itself

The last commit is for the people who never read the code. [Walkers had asked](source:@said#L3) what the bold lines mean, so the guide now tells them: heights are in metres, lines are 20 m apart, and [every fifth line carries a label](source:@guide#L7-L8).

The guide promises a *bold* line, while the code [only ever adds a label](source:@contours#L6-L9). Whatever draws the line heavier is not part of these changes.

If you read one thing after this, [read the guide itself](source:@guide#L1-L8). It is short, and it is what the walkers will see.
"##;

fn file(request: &Request, path: &str, side: Side) -> String {
    let held = request.manifest.sources().iter().find(|source| {
        let whole = matches!(&source.origin, Origin::File { side: held, block: None, .. } if *held == side);
        whole && source.origin.path() == Some(Path::new(path))
    });
    held.map_or_else(|| "missing".to_owned(), |source| source.id.clone())
}

fn message(request: &Request, nth: usize) -> String {
    let wanted = request.identity.resolved().commits.get(nth);
    let held = request.manifest.sources().iter().find(|source| matches!(&source.origin, Origin::Message { oid } if Some(oid) == wanted));
    held.map_or_else(|| "missing".to_owned(), |source| source.id.clone())
}

pub(crate) fn atlas(request: &Request) -> String {
    let text = match request.identity.format() {
        Format::Html => HTML,
        Format::Markdown => MARKDOWN,
    };
    filled(request, text)
}

pub(crate) fn other(request: &Request) -> String {
    filled(request, OTHER)
}

fn filled(request: &Request, text: &str) -> String {
    let named = [
        ("@contours-before", file(request, "src/contours.rs", Side::Old)),
        ("@contours", file(request, "src/contours.rs", Side::New)),
        ("@tiles", file(request, "src/tiles.rs", Side::New)),
        ("@test", file(request, "tests/contours.rs", Side::New)),
        ("@guide", file(request, "docs/guide.md", Side::New)),
        ("@labels", message(request, 1)),
        ("@said", message(request, 2)),
    ];
    named.iter().fold(text.to_owned(), |text, (name, id)| text.replace(name, id))
}
