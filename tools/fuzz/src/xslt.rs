//! Stylesheets: compiling and running them must end with a result or an
//! error, and a limit of steps must not change the outcome in another way.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{Document, ErrorCategory, EvaluationLimits, Node, Resources};

use crate::{CURRENT, Rng, mutate, start_watch};

/// Declarations that the stylesheets are made of.
const DECLARATIONS: &[&str] = &[
    "<xsl:template match='b'><xsl:param name='p' select='0' tunnel='yes'/>{$p}<xsl:next-match/></xsl:template>",
    "<xsl:template match='/'><o><xsl:apply-templates><xsl:with-param name='p' select='1' tunnel='yes'/><xsl:sort select='@n' data-type='number' order='descending'/></xsl:apply-templates></o></xsl:template>",
    "<xsl:template match='*' mode='m'><xsl:copy><xsl:copy-of select='@*'/><xsl:apply-templates mode='#current'/></xsl:copy></xsl:template>",
    "<xsl:mode on-no-match='shallow-copy' on-multiple-match='fail'/>",
    "<xsl:mode name='m' use-accumulators='#all' on-no-match='deep-skip'/>",
    "<xsl:template name='t'><xsl:param name='n' as='xs:integer' select='3'/><xsl:if test='$n gt 0'><xsl:call-template name='t'><xsl:with-param name='n' select='$n - 1'/></xsl:call-template></xsl:if></xsl:template>",
    "<xsl:function name='f:f' as='item()*' new-each-time='no'><xsl:param name='a'/><xsl:sequence select='$a, f:g#1($a)'/></xsl:function>",
    "<xsl:function name='f:g'><xsl:param name='a'/><xsl:choose><xsl:when test='$a'>1</xsl:when><xsl:otherwise><z/></xsl:otherwise></xsl:choose></xsl:function>",
    "<xsl:variable name='v' as='element()*'><xsl:for-each-group select='//b' group-by='@n, \"x\"' composite='yes'><g k='{current-grouping-key()}'>{current-group()}</g></xsl:for-each-group></xsl:variable>",
    "<xsl:variable name='w' static='yes' select='map { \"a\": 1 }'/><xsl:param name='q' use-when='$w?a = 1' select='$v, 2'/>",
    "<xsl:key name='k' match='b' use='@n'/><xsl:template match='key(\"k\", \"1\")' priority='3'>{key('k', '2')}</xsl:template>",
    "<xsl:accumulator name='c' as='xs:integer' initial-value='0'><xsl:accumulator-rule match='b' select='$value + 1'/><xsl:accumulator-rule match='a' phase='end' select='-$value'/></xsl:accumulator>",
    "<xsl:template match='c'><xsl:number level='multiple' count='a|b|c' format='1.a-i'/><xsl:number value='position()' format='Ww' ordinal='yes'/>{accumulator-before('c')}</xsl:template>",
    "<xsl:template match='text()[. = \"x\"]'><xsl:analyze-string select='\"a1b2\"' regex='([a-z])(\\d)'><xsl:matching-substring>{regex-group(2)}</xsl:matching-substring><xsl:fallback/></xsl:analyze-string></xsl:template>",
    "<xsl:template match='d'><xsl:iterate select='1 to 4'><xsl:param name='s' select='0'/><xsl:on-completion>{$s}</xsl:on-completion><xsl:choose><xsl:when test='. = 3'><xsl:break select='$s'/></xsl:when><xsl:otherwise><xsl:next-iteration><xsl:with-param name='s' select='$s + .'/></xsl:next-iteration></xsl:otherwise></xsl:choose></xsl:iterate></xsl:template>",
    "<xsl:template match='e'><xsl:merge><xsl:merge-source name='x' select='1, 3'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source select='2 to 3' sort-before-merge='yes'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-action>{current-merge-key()}{count(current-merge-group('x'))}</xsl:merge-action></xsl:merge></xsl:template>",
    "<xsl:template match='f'><xsl:try rollback-output='no'><xsl:sequence select='1 div 0'/><xsl:catch errors='err:* *:FOAR0001'>{$err:code}</xsl:catch></xsl:try><xsl:evaluate xpath='\"count(//b) + $x\"' context-item='/'><xsl:with-param name='x' select='2'/></xsl:evaluate></xsl:template>",
    "<xsl:template match='g'><h><xsl:on-non-empty>(</xsl:on-non-empty><xsl:where-populated><i/></xsl:where-populated><xsl:on-empty>-</xsl:on-empty></h><xsl:result-document href='r{position()}.xml' method='json'><xsl:map><xsl:map-entry key='1' select='array { 1 }'/></xsl:map></xsl:result-document></xsl:template>",
    "<xsl:template match='h'><xsl:element name='{name()}x' namespace='urn:{@n}'><xsl:attribute name='p:q' select='1, 2' separator='-'/><xsl:namespace name='r'>urn:r</xsl:namespace><xsl:comment>--</xsl:comment></xsl:element></xsl:template>",
    "<xsl:attribute-set name='s' use-attribute-sets='u'><xsl:attribute name='z' select='1'/></xsl:attribute-set><xsl:attribute-set name='u'/><xsl:template match='i'><i xsl:use-attribute-sets='s'/></xsl:template>",
    "<xsl:output method='html' indent='yes' use-character-maps='m'/><xsl:character-map name='m'><xsl:output-character character='x' string='&lt;'/></xsl:character-map>",
    "<xsl:strip-space elements='*'/><xsl:preserve-space elements='b'/><xsl:decimal-format name='f:d' decimal-separator=',' grouping-separator='.'/>",
    "<xsl:import-schema namespace='urn:t'><xs:schema targetNamespace='urn:t'><xs:element name='n' type='xs:int'/></xs:schema></xsl:import-schema><xsl:template match='a[b]' priority='9'><xsl:copy-of select='.' validation='lax'/></xsl:template>",
    "<xsl:template match='a'>{transform(map { 'stylesheet-node': doc('urn:s'), 'source-node': root() })?output}{snapshot(b[1])/..}{copy-of(b)}</xsl:template>",
    "<xsl:include href='urn:s'/>",
    "<xsl:import href='urn:s'/>",
    "<xsl:use-package name='urn:p' package-version='1.*'><xsl:accept component='*' names='*' visibility='private'/><xsl:override><xsl:function name='f:o'><xsl:sequence select='xsl:original()'/></xsl:function></xsl:override></xsl:use-package>",
    "<xsl:mode name='s' streamable='yes' on-no-match='shallow-copy'/><xsl:template match='*[@n]' mode='s'><xsl:param name='p' select='@n'/><xsl:copy><xsl:apply-templates select='b' mode='#current'/></xsl:copy></xsl:template>",
    "<xsl:template match='b' mode='s'><xsl:for-each-group select='*' group-adjacent='name()'><k>{current-group()/@n}</k></xsl:for-each-group><xsl:fork><xsl:sequence select='count(.//c)'/><xsl:sequence select='string(d)'/></xsl:fork></xsl:template>",
    "<xsl:template match='j'><xsl:source-document href='urn:s' streamable='yes'><xsl:for-each select='*/*[@name]'>{f:s(.), head(*/@select), sum(current()/@n)}</xsl:for-each><xsl:iterate select='//x'><xsl:break select='1'/></xsl:iterate></xsl:source-document></xsl:template>",
    "<xsl:function name='f:s' streamability='absorbing'><xsl:param name='a' as='node()*'/><xsl:sequence select='count($a//*[@*] | $a/self::*)'/></xsl:function><xsl:function name='f:t' streamability='shallow-descent'><xsl:param name='a' as='node()'/><xsl:sequence select='$a/*[position() lt 3]'/></xsl:function>",
    "<xsl:template match='b[2]'><u><xsl:text disable-output-escaping='yes'>&lt;x></xsl:text><xsl:try><xsl:value-of select='., \"&amp;\"' disable-output-escaping='yes'/><xsl:catch/></xsl:try>y</u></xsl:template>",
];

const FRAGMENTS: &[&str] = &[
    "<xsl:if test='1'>",
    "</xsl:if>",
    "<xsl:sequence select='.'/>",
    "<xsl:text>",
    "<xsl:apply-templates/>",
    "<xsl:next-match/>",
    "<xsl:copy/>",
    "<xsl:for-each select='//*'>",
    "</xsl:for-each>",
    "<xsl:copy-of select='/'/>",
    "<xsl:fallback/>",
    "<xsl:text disable-output-escaping='yes'>&lt;</xsl:text>",
    "<xsl:break/>",
    "<xsl:sort/>",
    "<xsl:document/>",
    "<xsl:message terminate='yes'/>",
    "<xsl:apply-imports/>",
    " as='xs:string'",
    " select='*'",
    " match='.'",
    " mode='#all'",
    " name='t'",
    " use-when='false()'",
    " _name='{1}'",
    " version='4.0'",
    " version='1.0'",
    " tunnel='yes'",
    " required='yes'",
    " static='yes'",
    " validation='strict'",
    " type='xs:integer'",
    " visibility='abstract'",
    "{",
    "}",
    "{.}",
    "{$v}",
    "{position()}",
    "{last()}",
    "{f:f(1)}",
    "{current()}",
    "{current-group()}",
    "{f:g#1}",
    "*",
    "//",
    "|",
    "[1]",
    "()",
    "'",
    "/",
    "a",
    "b",
    "#",
    "xsl:",
    "f:",
    "1",
    "-1",
    "$p",
];

const INCLUDED: &str =
    "<xsl:template match='b'>s<xsl:apply-templates/></xsl:template><xsl:variable name='v' select='7'/>";

fn module(declarations: &str) -> String {
    format!(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:xs='http://www.w3.org/2001/XMLSchema' \
         xmlns:err='http://www.w3.org/2005/xqt-errors' xmlns:f='urn:f' xmlns:p='urn:p' expand-text='yes'>{declarations}</xsl:stylesheet>"
    )
}

/// What the stylesheets can refer to.
struct Setting {
    source: Node,
    package: Node,
    resources: Arc<Resources>,
}

fn setting() -> Option<Setting> {
    let source = "<a n='1'>x<b n='2'>y</b><b n='1'><c/><d/></b> <e/><f/><g/><h n='3'/><i/><!--k--><?l m?></a>";
    let package = module("<xsl:function name='f:o' visibility='public'><xsl:sequence select='5'/></xsl:function>")
        .replace("<xsl:stylesheet ", "<xsl:package name='urn:p' package-version='1.1' ")
        .replace("</xsl:stylesheet>", "</xsl:package>");
    let mut resources = Resources::new();
    let included = Document::parse(&module(INCLUDED)).ok()?;
    resources.add_document("urn:s", included.root().document().clone());
    let root = |text: &str| Document::parse(text).ok().map(|d| d.root());
    Some(Setting { source: root(source)?, package: root(&package)?, resources: Arc::new(resources) })
}

const MAX_STEPS: u64 = 300_000;

fn limits(max_steps: u64) -> EvaluationLimits {
    EvaluationLimits { max_steps, max_sequence_length: 100_000, max_string_length: 1 << 20, ..Default::default() }
}

type Compiled = Result<Stylesheet, nimloth::Error>;

impl Setting {
    fn compile(&self, sheet: &Node, steps: u64, check_streamability: bool) -> Compiled {
        let builder = Stylesheet::builder().package(self.package.clone()).resources(Arc::clone(&self.resources));
        let builder = builder.allow_unescaped_output(true).check_streamability(check_streamability);
        builder.max_steps(steps).compile(sheet)
    }

    /// The results or the error as text, and the steps.
    fn transform(&self, sheet: &Stylesheet, steps: u64) -> (Result<String, nimloth::Error>, u64) {
        let run = Transformation::new(sheet).source(self.source.clone()).resources(Arc::clone(&self.resources));
        let outcome = run.limits(limits(steps)).max_stack_bytes(8 << 20).run();
        let steps = outcome.steps();
        let result = outcome.into_result().map(|results| {
            let all = [results.principal()].into_iter().chain(results.secondary());
            all.map(|r| r.serialize().unwrap_or_else(|e| e.to_string())).collect::<Vec<_>>().join("\n")
        });
        (result, steps)
    }

    /// Whether the transformation could be run and checked.
    fn check(&self, text: &str, position: u64) -> Result<bool, String> {
        let Ok(sheet) = Document::parse(text) else { return Ok(false) };
        let sheet = sheet.root();
        let is_limit = |e: &nimloth::Error| e.category() == ErrorCategory::Limit;
        let compiled = self.compile(&sheet, 1_000_000, false);
        // Checking adds one error, and nothing else.
        match (&compiled, self.compile(&sheet, 2_000_000, true)) {
            (Ok(_), Err(e)) if e.is("XTSE3430") => {}
            (Ok(_), Ok(_)) => {}
            (Err(a), Err(b)) if is_limit(a) || a.to_string() == b.to_string() => {}
            (a, b) => return Err(format!("{b:?} with the check of streamability instead of {a:?}")),
        }
        match (&compiled, self.compile(&sheet, position % 2_000, false)) {
            (_, Err(e)) if is_limit(&e) => {}
            (Ok(_), Ok(_)) => {}
            (Err(a), Err(b)) if a.to_string() == b.to_string() => {}
            (a, b) => return Err(format!("{b:?} with fewer steps for compiling instead of {a:?}")),
        }
        let Ok(compiled) = compiled else { return Ok(false) };
        let render = |r: Result<String, nimloth::Error>| r.unwrap_or_else(|e| e.to_string());
        let (result, spent) = self.transform(&compiled, MAX_STEPS);
        if spent >= MAX_STEPS || result.as_ref().is_err_and(is_limit) {
            return Ok(false);
        }
        let expected = render(result);
        // Names that are generated depend on the document.
        if text.contains("generate-id") {
            return Ok(true);
        }
        let exact = render(self.transform(&compiled, spent).0);
        if exact != expected {
            return Err(format!("{exact} with {spent} steps instead of {expected}"));
        }
        if spent > 0 {
            let fewer = position % spent;
            let (result, _) = self.transform(&compiled, fewer);
            if !result.as_ref().is_err_and(is_limit) {
                return Err(format!("{} with {fewer} of {spent} steps", render(result)));
            }
        }
        Ok(true)
    }
}

pub fn run(iterations: usize, seed: u64) -> usize {
    start_watch();
    std::panic::set_hook(Box::new(|_| {}));
    let Some(setting) = setting() else {
        println!("cannot set up the check of stylesheets");
        return 1;
    };
    let mut rng = Rng(seed);
    let (mut problems, mut checked) = (0, 0);
    for (i, declaration) in DECLARATIONS.iter().enumerate() {
        // As they are, all of them can be compiled with what they refer to.
        let others = DECLARATIONS.iter().enumerate().filter(|(j, _)| *j != i && ![24, 25].contains(j)).map(|(_, d)| *d);
        let sheet = Document::parse(&module(&format!("{declaration}{}", others.collect::<String>())));
        let outcome = sheet.and_then(|s| setting.compile(&s.root(), u64::MAX, false));
        // Its variable is also in another one.
        if let (Err(e), false) = (outcome, i == 24) {
            println!("INVALID {e}: {declaration}");
            problems += 1;
        }
    }
    for _ in 0..iterations {
        let mut declarations = String::new();
        for _ in 0..=rng.below(5) {
            let seed = rng.pick(DECLARATIONS);
            match rng.below(4) {
                0 => declarations.push_str(&mutate(&mut rng, seed, FRAGMENTS)),
                _ => declarations.push_str(seed),
            }
        }
        let text = module(&declarations);
        let position = rng.next();
        let start = Instant::now();
        if let Ok(mut current) = CURRENT.lock() {
            *current = Some((start, text.clone()));
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| setting.check(&text, position)));
        let elapsed = start.elapsed();
        match outcome {
            // A panic in the thread of a transformation becomes an error.
            Ok(Err(message)) => {
                problems += 1;
                println!("XSLT {message}: {declarations:?}");
            }
            Ok(Ok(_)) if elapsed > Duration::from_secs(3) => {
                problems += 1;
                println!("SLOW {elapsed:?}: {declarations:?}");
            }
            Ok(Ok(ran)) => checked += usize::from(ran),
            Err(_) => {
                problems += 1;
                println!("PANIC {declarations:?}");
            }
        }
    }
    if let Ok(mut current) = CURRENT.lock() {
        *current = None;
    }
    println!("{checked} transformations checked");
    problems
}

/// Bodies of a function that is called in an endless loop. `$s` is a string
/// of a megabyte, `$d` a document with 100,000 elements, `$n` are 100,000
/// integers. See [`crate::steps`].
const OPERATIONS: &[&str] = &[
    "<xsl:copy-of select='$d'/>",
    "<xsl:apply-templates select='$d' mode='copy'/>",
    "<xsl:apply-templates select='$d' mode='skip'/>",
    "<xsl:apply-templates select='$d/*/*[1]' mode='fails'/>",
    "<xsl:document><xsl:sequence select='$d'/></xsl:document>",
    "<e><xsl:sequence select='$n'/></e>",
    "<e>{$s}</e>",
    "<xsl:value-of select='$n' separator=', '/>",
    "<xsl:comment select='$s'/>",
    "<xsl:attribute name='a' select='$s'/>",
    "<xsl:text>a</xsl:text>",
    "<e xsl:use-attribute-sets='set'/>",
    "<xsl:for-each select='$n'><xsl:sort select='-.'/><xsl:sequence select='.'/></xsl:for-each>",
    "<xsl:perform-sort select='$d/*/*'><xsl:sort select='@a' lang='de'/></xsl:perform-sort>",
    "<xsl:for-each-group select='$n' group-by='. mod 1000'><xsl:sequence select='count(current-group())'/></xsl:for-each-group>",
    "<xsl:for-each-group select='$n' group-by='1 to 1000'><xsl:sequence select='1'/></xsl:for-each-group>",
    "<xsl:for-each-group select='$n' group-adjacent='. idiv 10'><xsl:sequence select='current-grouping-key()'/></xsl:for-each-group>",
    "<xsl:for-each-group select='$d/*/*' group-starting-with='*[f]'><xsl:sequence select='1'/></xsl:for-each-group>",
    "<xsl:for-each-group select='$d/*/*' group-ending-with='*[@a = 2]'><xsl:sequence select='1'/></xsl:for-each-group>",
    "<xsl:merge><xsl:merge-source select='$n'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-source select='$n'><xsl:merge-key select='.'/></xsl:merge-source><xsl:merge-action><xsl:sequence select='count(current-merge-group())'/></xsl:merge-action></xsl:merge>",
    "<xsl:iterate select='$n'><xsl:param name='x' select='0'/><xsl:on-completion select='$x'/><xsl:next-iteration><xsl:with-param name='x' select='$x + .'/></xsl:next-iteration></xsl:iterate>",
    "<xsl:for-each select='$d/*/*[last()]'><xsl:number/></xsl:for-each>",
    "<xsl:for-each select='$d/*/*[last()]/f'><xsl:number level='any' count='e | f[. = 1]'/></xsl:for-each>",
    "<xsl:for-each select='$d/*/*[last()]/f'><xsl:number level='multiple' count='*' from='q'/></xsl:for-each>",
    "<xsl:number value='$n' format='w'/>",
    "<xsl:number value='123456789123456789' format='A' ordinal='yes'/>",
    "<xsl:analyze-string select='$s' regex='[a-c]+'><xsl:matching-substring>x</xsl:matching-substring></xsl:analyze-string>",
    "<xsl:analyze-string select='$s' regex='(a|b)*c'><xsl:non-matching-substring>x</xsl:non-matching-substring></xsl:analyze-string>",
    "<xsl:sequence select='key(\"k\", \"1\", $d)'/>",
    "<xsl:variable name='c' as='document-node()'><xsl:document><xsl:copy-of select='$d/*/*[position() lt 1000]'/></xsl:document></xsl:variable><xsl:sequence select='key(\"k\", \"1\", $c)'/>",
    "<xsl:variable name='c' as='document-node()'><xsl:document><xsl:copy-of select='$d/*/*[position() lt 1000]'/></xsl:document></xsl:variable><xsl:sequence select='$c/accumulator-after(\"c\")'/>",
    "<xsl:sequence select='snapshot($d/*/*[1])'/>",
    "<xsl:sequence select='copy-of($d/*)'/>",
    "<xsl:map><xsl:for-each select='$n'><xsl:map-entry key='.' select='.'/></xsl:for-each></xsl:map>",
    "<xsl:evaluate xpath='\"1 + 1\"'/>",
    "<xsl:evaluate xpath='string-join((1 to 10000) ! \"1\", \",\")'/>",
    "<xsl:try><xsl:sequence select='error()'/><xsl:catch select='$err:description'/></xsl:try>",
    "<xsl:try><xsl:copy-of select='$d'/><xsl:sequence select='1 div 0'/><xsl:catch/></xsl:try>",
    "<xsl:message select='$d'/>",
    "<xsl:where-populated><e/></xsl:where-populated><xsl:on-empty select='1'/>",
    "<xsl:copy-of select='$d' validation='lax'/>",
    "<xsl:copy-of select='$d' copy-namespaces='no'/>",
    "<xsl:element name='e{$i}' namespace='urn:{$i}'/>",
    "<xsl:namespace name='p' select='$s'/>",
    "<xsl:call-template name='deep'><xsl:with-param name='n' select='1000'/></xsl:call-template>",
    "<xsl:sequence select='transform(map { \"stylesheet-node\": doc(\"urn:s\"), \"source-node\": $d })?output'/>",
    "<xsl:sequence select='transform(map { \"stylesheet-node\": doc(\"urn:s\"), \"cache\": false(), \"source-node\": $d })?output'/>",
];

const HELPERS: &str = "\
    <xsl:mode name='copy' on-no-match='shallow-copy'/><xsl:mode name='skip' on-no-match='shallow-skip'/><xsl:mode name='fails' on-no-match='text-only-copy'/>\
    <xsl:template match='*[following-sibling::*[@a = 2]]' mode='fails'/><xsl:template match='/*/*//f' mode='fails'/>\
    <xsl:key name='k' match='*' use='@a'/><xsl:attribute-set name='set'><xsl:attribute name='a' select='1'/></xsl:attribute-set>\
    <xsl:accumulator name='c' initial-value='0'><xsl:accumulator-rule match='*' select='$value + 1'/></xsl:accumulator>\
    <xsl:template name='deep'><xsl:param name='n'/><xsl:if test='$n gt 0'><xsl:call-template name='deep'><xsl:with-param name='n' select='$n - 1'/></xsl:call-template></xsl:if></xsl:template>\
    <xsl:variable name='s' select='string-join((1 to 350000) ! \"ab \")'/><xsl:variable name='n' select='1 to 100000'/>\
    <xsl:variable name='d' select='/'/><xsl:template match='/'>{count(for $i in 1 to 1000000000 return f:op($i))}</xsl:template>";

/// Measures every operation; returns the number of problems.
pub fn expensive(steps: u64, allowed: Duration) -> usize {
    let elements = "<e a='1'><f/></e>".repeat(100_000);
    let (Some(mut setting), Ok(source)) = (setting(), Document::parse(&format!("<r>{elements}</r>"))) else {
        println!("cannot set up the step check of stylesheets");
        return 1;
    };
    setting.source = source.root();
    let verbose = std::env::args().any(|a| a == "-v");
    let mut problems = 0;
    for operation in OPERATIONS {
        let function = format!("<xsl:function name='f:op'><xsl:param name='i'/>{operation}</xsl:function>");
        let compiled = Document::parse(&module(&format!("{HELPERS}{function}")))
            .and_then(|sheet| setting.compile(&sheet.root(), u64::MAX, false));
        let compiled = match compiled {
            Ok(compiled) => compiled,
            Err(e) => {
                println!("INVALID {operation}: {e}");
                problems += 1;
                continue;
            }
        };
        let start = Instant::now();
        let limits = EvaluationLimits { max_steps: steps, max_sequence_length: 5_000_000, ..Default::default() };
        let run = Transformation::new(&compiled).source(setting.source.clone());
        let outcome = run.resources(Arc::clone(&setting.resources)).limits(limits).run();
        let spent = outcome.steps();
        let outcome = outcome.into_result().map_or_else(|e| e.to_string(), |_| "finished".to_owned());
        let elapsed = start.elapsed();
        if elapsed > allowed {
            problems += 1;
            println!("SLOW {elapsed:?} for {spent} steps ({outcome}): {operation}");
        } else if verbose {
            println!("{elapsed:?} for {spent} steps ({outcome}): {operation}");
        }
    }
    problems
}
