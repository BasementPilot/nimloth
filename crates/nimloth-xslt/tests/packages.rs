//! Modules, packages, static parts and schemas (§3, §24, §25).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{compile_with, document, fails, files, gives, invalid, local, sheet, yields};
use nimloth_xdm::{AtomicValue, Item, QName, Result, Sequence};
use nimloth_xslt::{Stylesheet, Transformation};

fn package(name: &str, attributes: &str, content: &str) -> String {
    sheet(content)
        .replace("<xsl:stylesheet ", &format!("<xsl:package name='{name}' {attributes} "))
        .replace("</xsl:stylesheet>", "</xsl:package>")
}

/// Runs a stylesheet that can use packages.
fn using(packages: &[String], main: &str) -> Result<String> {
    let mut builder = Stylesheet::builder();
    for (i, package) in packages.iter().enumerate() {
        builder = builder.package(document(&format!("p{i}.xsl"), package).root());
    }
    let sheet = compile_with(builder, main)?;
    let source = document("in.xml", "<r/>");
    Transformation::new(&sheet).source(source.root()).run().into_result()?.principal().serialize()
}

#[track_caller]
fn using_fails(packages: &[String], main: &str, code: &str) {
    match using(packages, main) {
        Ok(found) => panic!("expected {code}, got {found}"),
        Err(e) => assert!(e.is(code), "expected {code}, got {e}"),
    }
}

#[test]
fn modules() {
    let resources = files(&[
        ("i.xsl", &sheet("<xsl:include href='sub/j.xsl'/><xsl:variable name='v' select='1'/>")),
        ("sub/j.xsl", &sheet("<xsl:variable name='w' select='static-base-uri()'/>")),
        ("self.xsl", &sheet("<xsl:include href='self.xsl'/>")),
        ("other.xml", "<a/>"),
        (
            "s.xsl",
            "<doc><x/><s:transform xml:id='e' version='3.0' xmlns:s='http://www.w3.org/1999/XSL/Transform'><s:variable name='v' select='\"e\"'/></s:transform></doc>",
        ),
    ]);
    let compile = |main: &str| compile_with(Stylesheet::builder().resources(resources.clone()), main);
    let run = |main: &str| {
        let sheet = compile(main).unwrap();
        let source = document("in.xml", "<r/>");
        Transformation::new(&sheet).source(source.root()).run().into_result().unwrap().principal().serialize().unwrap()
    };
    assert_eq!(
        run("<xsl:include href='i.xsl'/><xsl:template match='/'>{$v} {$w}</xsl:template>"),
        "1 http://example.com/sub/j.xsl"
    );
    assert_eq!(
        run("<xsl:import href='i.xsl'/><xsl:variable name='v' select='2'/><xsl:template match='/'>{$v}</xsl:template>"),
        "2"
    );
    assert_eq!(run("<xsl:include href='s.xsl#e'/><xsl:template match='/'>{$v}</xsl:template>"), "e");
    let code = |main: &str, code: &str| {
        let e = compile(main).unwrap_err();
        assert!(e.is(code), "{code}: {e}");
    };
    code("<xsl:include href='none.xsl'/>", "XTSE0165");
    code("<xsl:include href='self.xsl'/>", "XTSE0180");
    code("<xsl:import href='main.xsl'/>", "XTSE0210");
    code("<xsl:include href='other.xml'/>", "XTSE0150");
    code("<xsl:include href='i.xsl'/><xsl:variable name='v'/>", "XTSE0630");
    code("<xsl:variable name='x'><xsl:include href='i.xsl'/></xsl:variable>", "XTSE0170");
    // Imports may stand anywhere among the declarations.
    assert_eq!(
        run(
            "<xsl:variable name='z' select='$v'/><xsl:import href='i.xsl'/><xsl:template match='/'>{$z}</xsl:template>"
        ),
        "1"
    );
}

#[test]
fn outermost_elements() {
    let code = |text: &str, code: &str| {
        let e = Stylesheet::parse(text).unwrap_err();
        assert!(e.is(code), "{code}: {e}");
    };
    let xsl = "xmlns:xsl='http://www.w3.org/1999/XSL/Transform'";
    code("<a/>", "XTSE0150");
    code(&format!("<xsl:stylesheet {xsl}/>"), "XTSE0010");
    code(&format!("<xsl:template {xsl}/>"), "XTSE0010");
    code(&format!("<xsl:stylesheet {xsl} version='3.0'>x</xsl:stylesheet>"), "XTSE0120");
    code(&format!("<xsl:stylesheet {xsl} version='3.0'><a/></xsl:stylesheet>"), "XTSE0130");
    code(&format!("<xsl:stylesheet {xsl} version='3.0' default-collation='urn:none'/>"), "XTSE0125");
    code(&format!("<xsl:stylesheet {xsl} version='3.0' a='b'/>"), "XTSE0090");
    let simplified =
        Stylesheet::parse(&format!("<a xsl:version='3.0' {xsl}><xsl:value-of select='name(*)'/></a>")).unwrap();
    let source = document("in.xml", "<r/>");
    let result = Transformation::new(&simplified).source(source.root()).run().into_result().unwrap();
    assert!(result.principal().serialize().unwrap().ends_with("<a>r</a>"));
}

#[test]
fn static_parts() {
    gives(
        "<xsl:param name='p' static='yes' select='2'/><xsl:variable name='q' static='yes' select='$p + 1'/>\
         <xsl:template match='/'><xsl:if test='1' use-when='$q = 3'>a{$q}</xsl:if><b xsl:use-when='false()'/></xsl:template>\
         <xsl:nothing use-when='$q = 4'/>",
        "<r/>",
        "a3",
    );
    yields("<xsl:element _name='{\"a\" || 1}'/>", "<r/>", "<a1/>");
    invalid("<xsl:variable name='v' static='yes' select='/'/>", "XPDY0002");
    invalid(
        "<xsl:variable name='v' static='yes' select='$w'/><xsl:variable name='w' static='yes' select='1'/>",
        "XPST0008",
    );
    invalid("<xsl:variable name='v' static='yes'>x</xsl:variable>", "XTSE0010");
    invalid("<xsl:template match='/' use-when='nope()'/>", "XPST0017");
    invalid("<xsl:param name='p' static='yes' required='yes'/>", "XTDE0050");
    let number = Sequence::one(Item::Atomic(AtomicValue::integer(5)));
    let sheet = compile_with(
        Stylesheet::builder().parameter(local("p"), number),
        "<xsl:param name='p' static='yes' as='xs:integer' required='yes'/><xsl:template name='xsl:initial-template'>{$p}</xsl:template>",
    )
    .unwrap();
    assert_eq!(Transformation::new(&sheet).run().into_result().unwrap().principal().serialize().unwrap(), "5");
}

#[test]
fn components_of_packages() {
    let library = package(
        "urn:lib",
        "package-version='1.2'",
        "<xsl:function name='f:pub' visibility='public'><xsl:sequence select='f:priv()'/></xsl:function>\
         <xsl:function name='f:priv'><xsl:sequence select='\"private\"'/></xsl:function>\
         <xsl:function name='f:fin' visibility='final'><xsl:sequence select='1'/></xsl:function>\
         <xsl:function name='f:abs' visibility='abstract' as='xs:integer'/>\
         <xsl:function name='f:twice' visibility='public'><xsl:sequence select='2 * f:abs()'/></xsl:function>\
         <xsl:variable name='v' visibility='public' select='\"v\"'/>",
    );
    let main = |rest: &str, body: &str| {
        format!("<xsl:use-package name='urn:lib'>{rest}</xsl:use-package><xsl:template match='/'>{body}</xsl:template>")
    };
    let one = std::slice::from_ref(&library);
    let define = "<xsl:override><xsl:function name='f:abs' as='xs:integer'><xsl:sequence select='21'/></xsl:function></xsl:override>";
    assert_eq!(using(one, &main(define, "{f:pub()}{f:twice()}{$v}")).unwrap(), "private42v");
    // Abstract functions fail when they are called.
    using_fails(one, &main("", "{f:twice()}"), "XTDE3052");
    using_fails(one, &main("", "{f:priv()}"), "XPST0017");
    let replace = |name: &str, rest: &str| {
        format!(
            "<xsl:override><xsl:function name='f:{name}'{rest}><xsl:sequence select='0'/></xsl:function></xsl:override>"
        )
    };
    using_fails(one, &main(&replace("fin", ""), ""), "XTSE3060");
    using_fails(one, &main(&replace("new", ""), ""), "XTSE3058");
    using_fails(one, &main(&replace("abs", ""), ""), "XTSE3070");
    assert_eq!(using(one, &main("<xsl:override><xsl:function name='f:pub'><xsl:sequence select='xsl:original() || \"!\"'/></xsl:function></xsl:override>", "{f:pub()}")).unwrap(), "private!");
    let accept = |names: &str, visibility: &str| {
        format!("<xsl:accept component='function' names='{names}' visibility='{visibility}'/>")
    };
    using_fails(one, &main(&accept("f:pub#0", "hidden"), "{f:pub()}"), "XPST0017");
    using_fails(one, &main(&accept("f:none#0", "private"), ""), "XTSE3030");
    let error = using(one, &main(&accept("f:fin", "private"), "")).unwrap_err();
    assert!(error.is("XTSE3030") && error.message().ends_with("'f:fin'; the function is 'f:fin#0'"), "{error}");
    using_fails(one, &main(&accept("f:fin#0", "public"), ""), "XTSE3040");
    // Versions.
    let version = |v: &str| {
        format!(
            "<xsl:use-package name='urn:lib' package-version='{v}'/><xsl:template match='/'>{{f:fin()}}</xsl:template>"
        )
    };
    for v in ["1.2", "*", "1.*", "1.0+", "1.1 to 1.3", "to 2", "3, 1.2"] {
        assert_eq!(using(one, &version(v)).unwrap(), "1", "{v}");
    }
    for v in ["1.3", "2.*", "1.2.1+"] {
        using_fails(one, &version(v), "XTSE3000");
    }
    using_fails(one, &version("a.b"), "XTSE0020");
}

#[test]
fn modes_of_packages() {
    let library = package(
        "urn:lib",
        "",
        "<xsl:mode name='m' visibility='public'/><xsl:template match='a' mode='m'>lib<xsl:apply-templates mode='#current'/></xsl:template>",
    );
    let main = "<xsl:use-package name='urn:lib'><xsl:override><xsl:template match='b' mode='m'>main</xsl:template></xsl:override></xsl:use-package>\
                <xsl:template match='/'><xsl:variable name='t'><a><b/></a></xsl:variable><xsl:apply-templates select='$t' mode='m'/></xsl:template>";
    let one = [library];
    assert_eq!(using(&one, main).unwrap(), "libmain");
    using_fails(
        &one,
        "<xsl:use-package name='urn:lib'/><xsl:template match='b' mode='m'/><xsl:mode name='m'/>",
        "XTSE3050",
    );
    let two = [
        package("urn:a", "", "<xsl:template name='n' visibility='public'/>"),
        package("urn:b", "", "<xsl:template name='n' visibility='public'/>"),
    ];
    using_fails(&two, "<xsl:use-package name='urn:a'/><xsl:use-package name='urn:b'/>", "XTSE3050");
    let expose = package(
        "urn:c",
        "",
        "<xsl:expose component='template' names='*' visibility='public'/><xsl:template name='n'>x</xsl:template>",
    );
    assert_eq!(
        using(
            &[expose],
            "<xsl:use-package name='urn:c'/><xsl:template match='/'><xsl:call-template name='n'/></xsl:template>"
        )
        .unwrap(),
        "x"
    );
    let strict =
        package("urn:d", "declared-modes='no'", "<xsl:expose component='template' names='o' visibility='public'/>");
    using_fails(&[strict], "<xsl:use-package name='urn:d'/>", "XTSE3020");
}

const SCHEMA: &str = "<xsl:import-schema namespace='urn:f'><xs:schema targetNamespace='urn:f' xmlns='urn:f' elementFormDefault='qualified'>\
    <xs:simpleType name='small'><xs:restriction base='xs:integer'><xs:maxInclusive value='9'/></xs:restriction></xs:simpleType>\
    <xs:element name='n' type='small'/><xs:element name='r'><xs:complexType><xs:sequence><xs:element ref='n' maxOccurs='unbounded'/></xs:sequence>\
    <xs:attribute name='d' default='7'/></xs:complexType></xs:element></xs:schema></xsl:import-schema>";

#[test]
fn schemas() {
    let with = |body: &str| format!("{SCHEMA}<xsl:template match='/'>{body}</xsl:template>");
    let valid = "<xsl:variable name='e' as='element()'><f:r xsl:validation='strict'><f:n>3</f:n></f:r></xsl:variable>";
    gives(
        &with(&format!("{valid}{{$e/f:n instance of element(*, f:small)}}{{$e/@d}}{{data($e/f:n) + 1}}")),
        "<r/>",
        "true74",
    );
    fails(&with("<f:r xsl:validation='strict'><f:n>10</f:n></f:r>"), "<r/>", "XTTE1510");
    fails(&with("<f:x xsl:validation='strict'/>"), "<r/>", "XTTE1512");
    fails(&with("<f:r xsl:validation='lax'/>"), "<r/>", "XTTE1515");
    gives(&with("<f:x xsl:validation='lax'/>"), "<r/>", "<f:x xmlns:f=\"urn:f\"/>");
    fails(&with("<a xsl:type='f:small'>x</a>"), "<r/>", "XTTE1540");
    invalid(&with("<a xsl:type='f:none'/>"), "XTSE1520");
    invalid(&with("<a xsl:type='f:small' xsl:validation='strict'/>"), "XTSE1505");
    gives(
        &with(&format!(
            "{valid}<xsl:copy-of select='data($e/f:n)'/><xsl:variable name='c' as='element()'><xsl:copy-of select='$e' validation='strip'/></xsl:variable>{{$c/f:n instance of element(*, xs:untyped)}}"
        )),
        "<r/>",
        "3true",
    );
    gives(
        &format!(
            "{SCHEMA}<xsl:template match='schema-element(f:n)'>S</xsl:template><xsl:template match='/'>{valid}<xsl:apply-templates select='$e/*'/></xsl:template>"
        ),
        "<r/>",
        "S",
    );
    gives(&with("{f:small(4) instance of f:small}{f:small('4') + 1}"), "<r/>", "true5");
    fails(&with("{f:small(10)}"), "<r/>", "FORG0001");
    gives(&with("{type-available('f:small')}{type-available('f:none')}"), "<r/>", "truefalse");
    invalid(
        "<xsl:import-schema><xs:schema><xs:element name='a' type='b'/></xs:schema></xsl:import-schema>",
        "XTSE0220",
    );
    invalid(
        "<xsl:import-schema namespace='urn:g'><xs:schema targetNamespace='urn:f'/></xsl:import-schema>",
        "XTSE0215",
    );
    invalid("<xsl:template match='/' as='schema-element(f:n)'/>", "XPST0008");
    // The element that is divided by a comment keeps its normalized value.
    gives(
        &with(
            "<xsl:variable name='e' as='element()'><f:n xsl:validation='strict'> <xsl:comment>c</xsl:comment>5 </f:n></xsl:variable>[{string($e)}]",
        ),
        "<r/>",
        "[5]",
    );
}

#[test]
fn lowest_version() {
    let template = |text: &str| format!("<xsl:template name='t' visibility='public'>{text}</xsl:template>");
    let packages = ["1.9", "1.10", "2.0"].map(|v| package("urn:p", &format!("package-version='{v}'"), &template(v)));
    let found = |lowest: bool, wanted: &str| {
        let mut builder = nimloth_xslt::Stylesheet::builder().prefer_lowest_package_versions(lowest);
        for text in &packages {
            builder = builder.package(common::document("p.xsl", text).root());
        }
        let main = format!(
            "<xsl:use-package name='urn:p' package-version='{wanted}'/>\
             <xsl:template name='xsl:initial-template'><xsl:call-template name='t'/></xsl:template>"
        );
        let sheet = common::compile_with(builder, &main).unwrap();
        nimloth_xslt::Transformation::new(&sheet).run().into_result().unwrap().principal().serialize().unwrap()
    };
    assert_eq!([found(false, "*"), found(false, "1.*"), found(false, "1.9+")], ["2.0", "1.10", "2.0"]);
    assert_eq!([found(true, "*"), found(true, "1.10+"), found(true, "2.0")], ["1.9", "1.10", "2.0"]);
}

#[test]
fn rules_for_packages() {
    let library = package(
        "urn:lib",
        "",
        "<xsl:function name='f:a' visibility='public'><xsl:sequence select='1'/></xsl:function>\
         <xsl:function name='f:abs' visibility='abstract'/>\
         <xsl:mode name='m' visibility='public'/><xsl:template match='a' mode='m'/>",
    );
    let one = std::slice::from_ref(&library);
    let using_lib = |content: &str| format!("<xsl:use-package name='urn:lib'>{content}</xsl:use-package>");
    let function = |name: &str, body: &str| {
        format!("<xsl:function name='{name}' visibility='public'><xsl:sequence select='{body}'/></xsl:function>")
    };
    let overriding = |content: &str| using_lib(&format!("<xsl:override>{content}</xsl:override>"));
    let defined = function("f:abs", "2");
    using(one, &overriding(&defined)).unwrap();

    let accept = |component: &str, names: &str| {
        format!("<xsl:accept component='{component}' names='{names}' visibility='private'/>")
    };
    using(one, &using_lib(&format!("{}<xsl:override>{defined}</xsl:override>", accept("*", "*")))).unwrap();
    using_fails(one, &using_lib(&accept("*", "f:a")), "XTSE3032");
    let both = format!("{}<xsl:override>{defined}</xsl:override>", accept("function", "f:abs#0"));
    using_fails(one, &using_lib(&both), "XTSE3051");
    // A component of the same name, or the same override twice.
    using_fails(one, &format!("{}{}", overriding(&function("f:a", "3")), function("f:a", "4")), "XTSE0770");
    using_fails(one, &overriding(&function("f:a", "3").repeat(2)), "XTSE0770");
    let variable = "<xsl:variable name='v' visibility='public' select='1'/>";
    let with_variable = [package("urn:lib", "", variable)];
    using(&with_variable, &overriding(variable)).unwrap();
    using_fails(&with_variable, &format!("{}{variable}", overriding(variable)), "XTSE3055");
    using_fails(one, &overriding(&function("f:abs", "xsl:original()")), "XTSE3075");

    let rule = |attributes: &str, body: &str| {
        overriding(&format!("{defined}<xsl:template match='a' {attributes}>{body}</xsl:template>"))
    };
    using(one, &rule("mode='m'", "<xsl:next-match/>")).unwrap();
    for mode in ["", "mode='#all'", "mode='#unnamed'", "mode='#default'", "mode='m #default'"] {
        using_fails(one, &rule(mode, ""), "XTSE3440");
    }
    using_fails(one, &rule("mode='m'", "<xsl:apply-imports/>"), "XTSE3460");
}

#[test]
fn packages_that_cannot_be_used() {
    let own = |content: &str| compile_package(&package("urn:main", "", content));
    let function =
        |visibility: &str| format!("<xsl:function name='f:a' {visibility}><xsl:sequence select='1'/></xsl:function>");
    let expose = |component: &str, names: &str, visibility: &str| {
        format!("<xsl:expose component='{component}' names='{names}' visibility='{visibility}'/>")
    };
    own(&format!("{}{}", expose("*", "*", "public"), function(""))).unwrap();
    let code = |result: Result<Stylesheet>| result.map(drop).unwrap_err().code().local_name().to_owned();
    assert_eq!(code(own(&format!("{}{}", expose("*", "f:a", "public"), function("")))), "XTSE3022");
    assert_eq!(code(own(&format!("{}{}", expose("function", "f:a#0", "abstract"), function("")))), "XTSE3025");
    let private = function("visibility='private'");
    assert_eq!(code(own(&format!("{}{private}", expose("function", "f:a#0", "public")))), "XTSE3010");
    assert_eq!(code(own("<xsl:function name='f:a' visibility='abstract'/>")), "XTSE3080");

    let itself = package("urn:a", "", "<xsl:use-package name='urn:b'/>");
    let other = package("urn:b", "", "<xsl:use-package name='urn:a'/>");
    using_fails(&[itself, other], "<xsl:use-package name='urn:a'/>", "XTSE3005");
    // Only modules that the main module includes can use packages.
    let module = sheet("<xsl:use-package name='urn:c'/>");
    let build = |kind: &str| {
        let used = package("urn:c", "", "");
        let resources = files(&[("m.xsl", &module)]);
        let builder = Stylesheet::builder().resources(resources).package(document("c.xsl", &used).root());
        compile_with(builder, &format!("<xsl:{kind} href='m.xsl'/>"))
    };
    build("include").unwrap();
    assert_eq!(code(build("import")), "XTSE3008");
}

fn compile_package(text: &str) -> Result<Stylesheet> {
    Stylesheet::builder().compile(&document("main.xsl", text).root())
}

/// Documents were read with the rules for whitespace of the package that is run.
#[test]
fn whitespace_in_documents_that_packages_read() {
    let read = "<xsl:merge><xsl:merge-source for-each-source='\"d.xml\"' select='.'><xsl:merge-key select='1'/></xsl:merge-source>
                <xsl:merge-action><xsl:value-of select='count(d/node())'/></xsl:merge-action></xsl:merge>";
    let used = format!(
        "<xsl:strip-space elements='*'/><xsl:template name='m' visibility='public'>{read}</xsl:template>
         <xsl:function name='f:doc' visibility='public'><xsl:sequence select='count(doc(\"d.xml\")/d/node())'/></xsl:function>
         <xsl:function name='f:evaluate' visibility='public'>
         <xsl:evaluate xpath='\"count(doc(&quot;&quot;d.xml&quot;&quot;)/d/node())\"'/></xsl:function>"
    );
    let resources = files(&[("d.xml", "<d> <a/> </d>")]);
    let main = |content: &str| {
        let package = package("urn:u", "", &used);
        let builder = Stylesheet::builder().package(document("u.xsl", &package).root());
        let main = format!("<xsl:use-package name='urn:u'/><xsl:template match='/'>{content}</xsl:template>");
        let sheet = compile_with(builder, &main).unwrap();
        let run = Transformation::new(&sheet).source(document("in.xml", "<r/>").root()).resources(resources.clone());
        run.run().into_result().unwrap().principal().serialize().unwrap()
    };
    assert_eq!(main("<xsl:call-template name='m'/>"), "1");
    assert_eq!(main("{f:evaluate()}"), "1");
    assert_eq!(main("{f:doc()}"), "1");
}

#[test]
fn ranges_that_end_with_a_prefix() {
    let packages = |version: &str| {
        let version = format!("package-version='{version}'");
        [package("urn:p", &version, "<xsl:function name='f:v' visibility='public'>found</xsl:function>")]
    };
    let main = |range: &str| {
        format!(
            "<xsl:use-package name='urn:p' package-version='{range}'/><xsl:template match='/'>{{f:v()}}</xsl:template>"
        )
    };
    for (version, range) in [
        ("2.0.1", "to 2.*"),
        ("2.0.1", "1.0 to 2.*"),
        ("1", "1 to 1.0.*"),
        ("20261222123456789012345", "20261222123456789012344+"),
    ] {
        assert_eq!(using(&packages(version), &main(range)).unwrap(), "found", "{version} in {range}");
    }
    using_fails(&packages("3.0"), &main("to 2.*"), "XTSE3000");
    using_fails(&packages("1"), &main("1 to *"), "XTSE0020");
}

#[test]
fn rules_and_modes_of_other_packages() {
    let library = package(
        "urn:p",
        "",
        "<xsl:mode name='m' visibility='public'/><xsl:template match='r' mode='m'>lib</xsl:template>
         <xsl:mode/><xsl:template match='r'>unnamed of lib</xsl:template>
         <xsl:function name='f:current' visibility='public'><xsl:param name='n'/>
           <xsl:apply-templates select='$n' mode='#current'/></xsl:function>",
    );
    let used = "<xsl:use-package name='urn:p'/>";
    let rule = "<xsl:template match='r' DEFAULT>main</xsl:template>";
    let packages = [library];
    // Rules without the attribute are added to the default mode as well.
    using_fails(&packages, &format!("{used}{}", rule.replace("DEFAULT", "default-mode='m'")), "XTSE3050");
    using_fails(
        &packages,
        &format!("{used}{}", rule.replace("DEFAULT", "mode='#default' default-mode='m'")),
        "XTSE3050",
    );
    let main = format!("{used}<xsl:template match='/'>{{f:current(r)}}</xsl:template>{}", rule.replace("DEFAULT", ""));
    assert_eq!(using(&packages, &main).unwrap(), "unnamed of lib");
}

#[test]
fn overriding_rules_in_typed_modes() {
    let schema = "<xsl:import-schema><xs:schema><xs:element name='a' type='xs:integer'/>
        <xs:element name='c' type='xs:integer' substitutionGroup='a'/></xs:schema></xsl:import-schema>";
    let library = |typed: &str| {
        [package(
            "urn:p",
            "",
            &format!(
                "{schema}<xsl:mode name='m' visibility='public' typed='{typed}'/>
                 <xsl:template match='a' mode='m'>lib</xsl:template>"
            ),
        )]
    };
    let main = |name: &str| {
        format!(
            "{schema}<xsl:use-package name='urn:p'><xsl:override><xsl:template match='{name}' mode='m'>main</xsl:template>
             </xsl:override></xsl:use-package><xsl:template match='/'><xsl:variable name='c' as='element()'>
             <c xsl:validation='strict'>1</c></xsl:variable><xsl:apply-templates select='$c' mode='m'/></xsl:template>"
        )
    };
    assert_eq!(using(&library("strict"), &main("a")).unwrap(), "main");
    assert_eq!(using(&library("lax"), &main("a")).unwrap(), "main");
    assert_eq!(using(&library("lax"), &main("zzz")).unwrap(), "lib");
    using_fails(&library("strict"), &main("zzz"), "XTSE3105");
}

#[test]
fn many_overriding_functions() {
    let functions = |visibility: &str, body: &str| {
        (0..1500)
            .map(|i| {
                format!(
                    "<xsl:function name='f:f{i}' visibility='{visibility}'><xsl:param name='x'/>{body}</xsl:function>"
                )
            })
            .collect::<String>()
    };
    let library = [package("urn:p", "", &functions("public", "<xsl:sequence select='$x + 1'/>"))];
    let start = std::time::Instant::now();
    let own = functions("public", "<xsl:sequence select='2 * xsl:original($x)'/>");
    let main = format!(
        "<xsl:use-package name='urn:p'><xsl:override>{own}</xsl:override></xsl:use-package>
         <xsl:template match='/'>{{f:f0(1), f:f1499(2)}}</xsl:template>"
    );
    assert_eq!(using(&library, &main).unwrap(), "4 6");
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
    let outside = "<xsl:use-package name='urn:p'><xsl:override><xsl:function name='f:f1' visibility='public'>
        <xsl:param name='x'/><xsl:sequence select='xsl:original($x)'/></xsl:function></xsl:override></xsl:use-package>
        <xsl:template match='/'>{xsl:original(1)}</xsl:template>";
    using_fails(&library, outside, "XPST0017");
}

/// The URI of a name can have the sign that divides names and arities.
#[test]
fn names_of_components_with_signs_in_their_uris() {
    let library = [package(
        "urn:p",
        "",
        "<xsl:function name='Q{http://x#}g'>7</xsl:function>
         <xsl:function name='Q{http://x#}h'><xsl:param name='a'/>8</xsl:function>
         <xsl:expose component='function' names='Q{http://x#}*' visibility='private'/>
         <xsl:expose component='function' names='Q{http://x#}g#0 Q{http://x#}h#1' visibility='public'/>",
    )];
    let main = "<xsl:use-package name='urn:p'/><xsl:template match='/'><xsl:sequence select='Q{http://x#}g(), Q{http://x#}h(1)'/></xsl:template>";
    assert_eq!(using(&library, main).unwrap(), "78");
}

/// §3.5.3.2 and §3.5.3.3 for parameters.
#[test]
fn parameters_of_packages() {
    let library = |content: &str| [package("urn:p", "", content)];
    let main = |children: &str, value: &str| {
        format!(
            "<xsl:use-package name='urn:p'>{children}</xsl:use-package><xsl:template match='/'>{value}</xsl:template>"
        )
    };
    let param = library("<xsl:param name='p' select='1'/>");
    let accept = |names: &str, visibility: &str| {
        format!("<xsl:accept component='variable' names='{names}' visibility='{visibility}'/>")
    };
    assert_eq!(using(&param, &main(&accept("*", "hidden"), "{$p}")).unwrap(), "1");
    using_fails(&param, &main(&accept("p", "private"), ""), "XTSE3030");
    let required = library("<xsl:param name='p' required='yes'/>");
    let change = |content: &str| format!("<xsl:override>{content}</xsl:override>");
    assert_eq!(using(&required, &main(&change("<xsl:param name='p' select='5'/>"), "{$p}")).unwrap(), "5");
    let tunnel = "<xsl:template name='t' visibility='public'><xsl:param name='x' tunnel='yes'/></xsl:template>";
    let other = change(&tunnel.replace(" visibility='public'", "").replace(" tunnel='yes'", ""));
    using_fails(&library(tunnel), &main(&other, ""), "XTSE3070");
}

/// Packages are compiled for each use, which counts.
#[test]
fn packages_that_are_used_very_often() {
    let packages: Vec<String> = (0..20)
        .map(|i| {
            let uses = format!("<xsl:use-package name='urn:p{}'/>", i + 1).repeat(if i < 19 { 2 } else { 0 });
            package(&format!("urn:p{i}"), "", &uses)
        })
        .collect();
    let mut builder = Stylesheet::builder().max_steps(3_000_000);
    for package in &packages {
        builder = builder.package(document("p.xsl", package).root());
    }
    let error = compile_with(builder, "<xsl:use-package name='urn:p0'/>").unwrap_err();
    assert!(error.is("XPDY0130"), "{error}");
}

/// §3.5.3.3: what counts as the same signature.
#[test]
fn equal_signatures_of_templates() {
    let library = |children: &str| {
        [package("urn:p", "", &format!("<xsl:template name='t' visibility='public'>{children}</xsl:template>"))]
    };
    let main = |children: &str, call: &str| {
        format!(
            "<xsl:use-package name='urn:p'><xsl:override><xsl:template name='t'>{children}</xsl:template></xsl:override>
             </xsl:use-package><xsl:template match='/'>{call}</xsl:template>"
        )
    };
    let call = "<xsl:call-template name='t'/>";
    // Without `xsl:context-item` it is optional and any item.
    let any = "<xsl:context-item as='item()'/>";
    assert_eq!(using(&library(&format!("{any}a")), &main("b", call)).unwrap(), "b");
    assert_eq!(using(&library("a"), &main(&format!("{any}b"), call)).unwrap(), "b");
    using_fails(&library(&format!("{any}a")), &main("<xsl:context-item as='node()'/>b", call), "XTSE3070");
    using_fails(&library("a"), &main("<xsl:context-item use='required'/>b", call), "XTSE3070");
    // Only what `required` says counts, not whether there is a value.
    let (without, with) = ("<xsl:param name='p' as='xs:integer'/>", "<xsl:param name='p' as='xs:integer' select='1'/>");
    let given = "<xsl:call-template name='t'><xsl:with-param name='p' select='3'/></xsl:call-template>";
    assert_eq!(using(&library(without), &main(&format!("{with}{{$p}}"), given)).unwrap(), "3");
    assert_eq!(using(&library(with), &main(&format!("{without}{{$p}}"), given)).unwrap(), "3");
    assert_eq!(using(&library("a"), &main(&format!("{without}b"), "x")).unwrap(), "x");
    let required = "<xsl:param name='p' as='xs:integer' required='yes'/>";
    using_fails(&library(without), &main(required, given), "XTSE3070");
    using_fails(&library("a"), &main(required, given), "XTSE3070");
}

/// §3.5.3.1: components of used packages are in the package as well.
#[test]
fn exposing_components_of_used_packages() {
    let library = [package(
        "urn:p",
        "",
        "<xsl:function name='f:g' visibility='public'>1</xsl:function><xsl:function name='f:h'>0</xsl:function>",
    )];
    let main = |children: &str, name: &str| {
        package(
            "urn:main",
            "",
            &format!(
                "<xsl:use-package name='urn:p'>{children}</xsl:use-package><xsl:mode/>
                 <xsl:expose component='function' names='{name}' visibility='public'/>
                 <xsl:template match='/'>{{f:g()}}</xsl:template>"
            ),
        )
    };
    let run = |main: &str| {
        let main = document("main.xsl", main);
        let sheet = Stylesheet::builder().package(document("p.xsl", &library[0]).root()).compile(&main.root())?;
        let source = document("in.xml", "<r/>");
        Transformation::new(&sheet).source(source.root()).run().into_result()?.principal().serialize()
    };
    let change = "<xsl:override><xsl:function name='f:g'>2</xsl:function></xsl:override>";
    assert_eq!(run(&main("", "f:g#0")).unwrap(), "1");
    assert_eq!(run(&main(change, "f:g#0")).unwrap(), "2");
    for missing in ["f:g#1", "f:i#0"] {
        assert!(run(&main("", missing)).unwrap_err().is("XTSE3020"), "{missing}");
    }
}

/// §3.5.3.2: a private component cannot be named, not even to hide it.
#[test]
fn accepting_private_components() {
    let library = [package("urn:p", "", "<xsl:function name='f:g'>1</xsl:function>")];
    let main = |names: &str| {
        format!(
            "<xsl:use-package name='urn:p'><xsl:accept component='function' names='{names}' visibility='hidden'/>
             </xsl:use-package><xsl:template match='/'>x</xsl:template>"
        )
    };
    using_fails(&library, &main("f:g#0"), "XTSE3040");
    assert_eq!(using(&library, &main("f:*")).unwrap(), "x");
}

/// §3.5.3.4: it is only another name for the function.
#[test]
fn names_of_original_functions() {
    let library =
        [package("urn:p", "", "<xsl:function name='f:g' visibility='public'><xsl:param name='a'/>{$a}</xsl:function>")];
    let main = "<xsl:use-package name='urn:p'><xsl:override><xsl:function name='f:g'><xsl:param name='a'/>
        <xsl:sequence select='function-name(xsl:original#1) = xs:QName(\"f:g\"), xsl:original#1($a), xsl:original(?)($a),
            function-available(\"xsl:original\"), exists(function-lookup(xs:QName(\"xsl:original\"), 1))'/></xsl:function>
        </xsl:override></xsl:use-package><xsl:template match='/'>{f:g(5)}</xsl:template>";
    assert_eq!(using(&library, main).unwrap(), "true 55 false false");
}

#[test]
fn modes_of_overriding_rules() {
    let library = [package(
        "urn:p",
        "",
        "<xsl:mode name='m' visibility='public'/><xsl:mode name='n' visibility='public'/><xsl:template match='.' mode='m n'>a</xsl:template>",
    )];
    let main = |mode: &str| {
        format!(
            "<xsl:use-package name='urn:p'><xsl:override><xsl:template match='.' mode='{mode}'>b</xsl:template></xsl:override>
             </xsl:use-package><xsl:template match='/'><xsl:apply-templates select='1' mode='m'/>
             <xsl:apply-templates select='1' mode='n'/></xsl:template>"
        )
    };
    assert_eq!(using(&library, &main("m")).unwrap(), "ba");
    assert_eq!(using(&library, &main(" n  m ")).unwrap(), "bb");
    for wrong in ["", " ", "m m", "m n m", "#current", "1"] {
        using_fails(&library, &main(wrong), "XTSE0550");
    }
    using_fails(&library, &main("#all"), "XTSE3440");
}

/// §3.5.4.1: an attribute `default-mode` is a reference, whether something uses it or not.
#[test]
fn default_modes_that_are_not_declared() {
    let run = |attributes: &str, content: &str| {
        let main = document("main.xsl", &package("urn:main", attributes, content));
        let sheet = Stylesheet::builder().compile(&main.root())?;
        let source = document("in.xml", "<r/>");
        Transformation::new(&sheet).source(source.root()).run().into_result()?.principal().serialize()
    };
    let declared = "<xsl:mode/><xsl:mode name='m'/>";
    let rule = |attributes: &str, content: &str| {
        format!("{declared}<xsl:template match='/' {attributes}>{content}</xsl:template>")
    };
    let inside = |mode: &str| rule("", &format!("<e xsl:default-mode='{mode}'>1</e>"));
    assert_eq!(run("", &inside("m")).unwrap(), "<e>1</e>");
    assert_eq!(run("", &rule("default-mode='m' mode='#unnamed'", "1")).unwrap(), "1");
    assert_eq!(run("declared-modes='no'", &inside("z")).unwrap(), "<e>1</e>");
    for content in [
        inside("z"),
        rule("default-mode='z' mode='#unnamed'", "1"),
        rule("", "<xsl:sequence select='1' default-mode='z'/>"),
        "<xsl:mode name='m'/><xsl:template match='/' mode='m' default-mode='#unnamed'>1</xsl:template>".to_owned(),
    ] {
        assert!(run("", &content).unwrap_err().is("XTSE3085"), "{content}");
    }
    assert!(run("default-mode='z'", &rule("mode='#unnamed'", "1")).unwrap_err().is("XTSE3085"));
}

/// §3.5.6
#[test]
fn several_declarations_of_the_context_item() {
    let item = |attributes: &str| format!("<xsl:global-context-item {attributes}/>");
    let run = |main: &str, included: &str| {
        let resources = files(&[("i.xsl", &sheet(included))]);
        let content = format!("{main}<xsl:template match='/'>x</xsl:template>");
        compile_with(Stylesheet::builder().resources(resources), &content).map(|_| ())
    };
    let include = "<xsl:include href='i.xsl'/>";
    run(&format!("{}{include}", item("use='optional'")), &item("as='item()'")).unwrap();
    run(&format!("{}{include}", item("")), &item("use=' optional '")).unwrap();
    let wrong = [
        // Two in one module, also with another one between them.
        (format!("{0}{include}{0}", item("")), item("")),
        (format!("{include}{0}{0}", item("")), String::new()),
        (format!("{}{include}", item("")), item("as='node()'")),
        (format!("{}{include}", item("")), item("use='required'")),
    ];
    for (main, included) in wrong {
        assert!(run(&main, &included).unwrap_err().is("XTSE3087"), "{main}");
    }
}

/// §9.5: whoever starts the transformation can give values for parameters of used packages as well.
#[test]
fn values_for_parameters_of_used_packages() {
    let run = |library: &str, main: &str, given: &[(&str, &str)]| {
        let library = [
            package(
                "urn:q",
                "",
                "<xsl:param name='q' select='0'/><xsl:function name='f:q' visibility='public'>{$q}</xsl:function>",
            ),
            package("urn:p", "", library),
        ];
        let mut builder = Stylesheet::builder();
        for (i, package) in library.iter().enumerate() {
            builder = builder.package(document(&format!("p{i}.xsl"), package).root());
        }
        let sheet = compile_with(builder, main)?;
        let source = document("in.xml", "<r/>");
        let mut transformation = Transformation::new(&sheet).source(source.root());
        for (name, value) in given {
            transformation = transformation.parameter(QName::local(name), Sequence::from(*value));
        }
        let outcome = transformation.run();
        let warnings = outcome.warnings().len();
        Ok::<_, nimloth_xdm::Error>((outcome.into_result()?.principal().serialize()?, warnings))
    };
    let library =
        "<xsl:param name='p' required='yes'/><xsl:function name='f:p' visibility='public'>{$p}</xsl:function>";
    let main = "<xsl:use-package name='urn:p'/><xsl:template match='/'>{f:p()}</xsl:template>";
    assert_eq!(run(library, main, &[("p", "7")]).unwrap(), ("7".to_owned(), 0));
    assert!(run(library, main, &[]).unwrap_err().is("XTDE0050"));
    assert_eq!(run(library, main, &[("p", "7"), ("z", "8")]).unwrap(), ("7".to_owned(), 1));
    // Through several packages.
    let through = "<xsl:use-package name='urn:q'/><xsl:function name='f:p' visibility='public'>{f:q()}</xsl:function>";
    assert_eq!(run(through, main, &[]).unwrap().0, "0");
    assert_eq!(run(through, main, &[("q", "3")]).unwrap(), ("3".to_owned(), 0));
    // A variable that replaces the parameter is none.
    let change = "<xsl:use-package name='urn:p'><xsl:override><xsl:variable name='p' select='5'/></xsl:override></xsl:use-package>
        <xsl:template match='/'>{f:p()}</xsl:template>";
    assert_eq!(run(library, change, &[("p", "7")]).unwrap(), ("5".to_owned(), 1));
    let change = change.replace("xsl:variable name='p' select='5'", "xsl:param name='p' select='$xsl:original || 5'");
    let with_default = library.replace("required='yes'", "select='1'");
    assert_eq!(run(&with_default, &change, &[("p", "7")]).unwrap(), ("7".to_owned(), 0));
    assert_eq!(run(&with_default, &change, &[]).unwrap(), ("15".to_owned(), 0));
}

/// §3.15
#[test]
fn several_schemas_for_one_namespace() {
    let element = |name: &str, ty: &str| {
        format!(
            "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='{name}' type='xs:{ty}'/></xs:schema>"
        )
    };
    let (n, m) = (element("n", "int"), element("m", "int"));
    let imported = format!("<xsl:import-schema>{}</xsl:import-schema>", element("m", "date"));
    let resources =
        files(&[("n.xsd", &n), ("m.xsd", &m), ("other.xsd", &element("n", "date")), ("i.xsl", &sheet(&imported))]);
    let run = |declarations: &str, content: &str| {
        let main = format!("{declarations}<xsl:template match='/'>{content}</xsl:template>");
        let sheet = compile_with(Stylesheet::builder().resources(std::sync::Arc::clone(&resources)), &main)?;
        let source = document("in.xml", "<r/>");
        let result = Transformation::new(&sheet).source(source.root()).run().into_result()?.principal().serialize()?;
        Ok::<_, nimloth_xdm::Error>((result, sheet.warnings().to_vec()))
    };
    let import = |location: &str| format!("<xsl:import-schema schema-location='{location}'/>");
    let both = "<o><n xsl:validation='strict'>1</n><m xsl:validation='strict'>2</m></o>";
    assert_eq!(run(&(import("n.xsd") + &import("m.xsd")), both).unwrap().0, "<o><n>1</n><m>2</m></o>");
    let inline = format!("<xsl:import-schema>{n}</xsl:import-schema>");
    assert_eq!(run(&format!("{inline}{inline}{}", import("m.xsd")), both).unwrap().0, "<o><n>1</n><m>2</m></o>");
    assert!(run(&(import("n.xsd") + &import("other.xsd")), both).unwrap_err().is("XTSE0220"));
    // Those of imported modules do not count beside them.
    assert_eq!(
        run(&format!("<xsl:import href='i.xsl'/>{}{}", import("n.xsd"), import("m.xsd")), both).unwrap().1.len(),
        0
    );
    // One that is not there is an error only for what refers to it.
    let (result, warnings) = run(&import("gone.xsd"), "<n/>").unwrap();
    assert_eq!((result.as_str(), warnings.len()), ("<n/>", 1), "{warnings:?}");
    let error = run(&import("gone.xsd"), "<n xsl:type='t'/>").unwrap_err();
    assert!(error.is("XTSE1520") && error.message().contains("gone.xsd"), "{error}");
}

/// §5.1.3
#[test]
fn modes_in_reserved_namespaces() {
    for content in [
        "<xsl:template match='/' mode='xs:m'/>",
        "<xsl:template match='/'><xsl:apply-templates mode='fn:m'/></xsl:template>",
        "<xsl:template match='/' default-mode='xs:m'/>",
        "<xsl:template match='/'><e xsl:default-mode='map:m'/></xsl:template>",
    ] {
        fails(content, "<r/>", "XTSE0080");
    }
    gives("<xsl:template match='/' mode='#default f:m'>1</xsl:template>", "<r/>", "1");
}

/// One part of a schema needs a known namespace, and a later one brings its own document for it.
#[test]
fn known_schemas_beside_own_ones() {
    let schema = |attributes: &str, content: &str| {
        format!("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' {attributes}>{content}</xs:schema>")
    };
    for (namespace, name, kind) in [
        ("http://www.w3.org/XML/1998/namespace", "lang", "attribute"),
        ("http://www.w3.org/2005/xpath-functions", "map", "element"),
    ] {
        let own =
            schema(&format!("targetNamespace='{namespace}'"), &format!("<xs:{kind} name='{name}' type='xs:string'/>"));
        let part = |location: &str, name: &str, content: &str| {
            let import = format!("<xs:import namespace='{namespace}' {location}/>");
            let element = format!("<xs:element name='{name}'><xs:complexType>{content}</xs:complexType></xs:element>");
            schema("targetNamespace='urn:v' xmlns:fn='http://www.w3.org/2005/xpath-functions'", &(import + &element))
        };
        let first = match kind {
            "attribute" => "<xs:attribute ref='xml:lang'/>",
            _ => "<xs:sequence><xs:element ref='fn:map'/></xs:sequence>",
        };
        let (first, second) = (part("", "a", first), part("schemaLocation='own.xsd'", "b", ""));
        let all = "<xs:include schemaLocation='first.xsd'/><xs:include schemaLocation='second.xsd'/>";
        let all = schema("targetNamespace='urn:v'", all);
        let resources = files(&[("own.xsd", &own), ("first.xsd", &first), ("second.xsd", &second), ("all.xsd", &all)]);
        let import = "<xsl:import-schema namespace='urn:v' schema-location='all.xsd'/>";
        let known = format!("<xsl:import-schema namespace='{namespace}'/>");
        for declarations in [import.to_owned(), format!("{import}{known}"), format!("{known}{import}")] {
            let builder = Stylesheet::builder().resources(std::sync::Arc::clone(&resources));
            if let Err(error) = compile_with(builder, &declarations) {
                panic!("{declarations}: {error}");
            }
        }
        // Without a document of its own the known one counts.
        let resources = files(&[("first.xsd", &first)]);
        let import = "<xsl:import-schema namespace='urn:v' schema-location='first.xsd'/>";
        let sheet = compile_with(Stylesheet::builder().resources(resources), &format!("{import}{known}")).unwrap();
        assert!(sheet.warnings().is_empty(), "{:?}", sheet.warnings());
    }
}

/// §3.15: the schemas that need no document are there once, however often they are imported, and give way to a document.
#[test]
fn imports_of_known_schemas() {
    let resources = files(&[
        (
            "xml.xsd",
            "<xs:schema targetNamespace='http://www.w3.org/XML/1998/namespace' xmlns:xs='http://www.w3.org/2001/XMLSchema'>\
             <xs:attribute name='lang' type='xs:language'/><xs:attribute name='own' type='xs:int'/></xs:schema>",
        ),
        (
            "a.xsd",
            "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:import namespace='http://www.w3.org/XML/1998/namespace' schemaLocation='xml.xsd'/>\
             <xs:element name='e'><xs:complexType><xs:attribute ref='xml:lang'/></xs:complexType></xs:element></xs:schema>",
        ),
    ]);
    let run = |declarations: &str, content: &str| {
        let main = format!("{declarations}<xsl:template match='/'>{content}</xsl:template>");
        let sheet = compile_with(Stylesheet::builder().resources(std::sync::Arc::clone(&resources)), &main)?;
        let source = document("in.xml", "<r/>");
        Transformation::new(&sheet).source(source.root()).run().into_result()?.principal().serialize()
    };
    let functions = "<xsl:import-schema namespace='http://www.w3.org/2005/xpath-functions'/>";
    let content = "<fn:number xsl:validation='strict'>1</fn:number>";
    let number = run(functions, content).unwrap();
    assert_eq!(run(&functions.repeat(2), content).unwrap(), number);
    let xml = "<xsl:import-schema namespace='http://www.w3.org/XML/1998/namespace'/>";
    let located = xml.replace("/>", " schema-location='xml.xsd'/>");
    let lang = "<e><xsl:attribute name='xml:lang' validation='strict'>de</xsl:attribute></e>";
    let own = "<e><xsl:attribute name='xml:own' validation='strict'>1</xsl:attribute></e>";
    for declarations in [xml.repeat(2), format!("{xml}{located}"), format!("{located}{xml}{located}")] {
        assert_eq!(run(&declarations, lang).unwrap(), "<e xml:lang=\"de\"/>", "{declarations}");
        assert_eq!(run(&declarations, own).is_ok(), declarations.contains("xml.xsd"), "{declarations}");
    }
    let schema = "<xsl:import-schema schema-location='a.xsd'/>";
    let typed = "<e xsl:validation='strict' xml:lang='de'/>";
    for declarations in
        [schema.to_owned(), format!("{schema}{xml}"), format!("{xml}{schema}"), format!("{schema}{located}")]
    {
        assert_eq!(run(&declarations, typed).unwrap(), "<e xml:lang=\"de\"/>", "{declarations}");
    }
}

/// Packages that each use the next two were compiled twice as often with each of them.
#[test]
fn packages_that_are_used_again_and_again() {
    let packages = |count: usize| {
        let mut all = Vec::new();
        for i in 1..=count {
            for name in ["p", "q"] {
                let uses = match i < count {
                    true => format!("<xsl:use-package name='p{0}'/><xsl:use-package name='q{0}'/>", i + 1),
                    false => String::new(),
                };
                all.push(format!(
                    "<xsl:package name='{name}{i}' package-version='1' version='3.0' \
                     xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>{uses}<xsl:variable name='v' select='1'/></xsl:package>"
                ));
            }
        }
        all
    };
    let main = "<xsl:use-package name='p1'/><xsl:template match='/'><o/></xsl:template>";
    assert_eq!(using(&packages(6), main).unwrap(), "<o/>");
    let error = using(&packages(30), main).unwrap_err();
    assert_eq!(error.category(), nimloth_xdm::ErrorCategory::Limit, "{error}");
}
