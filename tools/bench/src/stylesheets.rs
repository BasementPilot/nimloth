//! Stylesheets of the kinds that are common in practice, for documents in memory.

use std::hint::black_box;
use std::time::Duration;

use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{Document, Error};

/// Those that also run in processors of XSLT 1.0 and 2.0, to compare them.
const SHEETS: [(&str, &str, &str); 8] = [
    (
        "identity",
        "1.0",
        "<xsl:template match='@*|node()'><xsl:copy><xsl:apply-templates select='@*|node()'/></xsl:copy></xsl:template>
         <xsl:template match='item'/>",
    ),
    (
        "table",
        "1.0",
        "<xsl:template match='/'><html><body><table><xsl:for-each select='orders/order'>
           <xsl:sort select='@day' data-type='number'/><tr class='r{position() mod 2}'>
           <td><xsl:value-of select='@id'/></td><td><xsl:value-of select=\"translate(customer, 'abc', 'ABC')\"/></td>
           <td><xsl:value-of select=\"format-number(item * 2, '0.00')\"/></td></tr></xsl:for-each>
         </table></body></html></xsl:template>",
    ),
    (
        "rules",
        "1.0",
        "<xsl:strip-space elements='*'/>
         <xsl:template match='/orders'><list><xsl:apply-templates/></list></xsl:template>
         <xsl:template match='order'><entry nr='{@id}'><xsl:apply-templates select='customer'/>
           <xsl:apply-templates select='item'/></entry></xsl:template>
         <xsl:template match='order[@day = 7]'><week nr='{@id}'><xsl:apply-templates/></week></xsl:template>
         <xsl:template match='order/customer'><name><xsl:value-of select='.'/></name></xsl:template>
         <xsl:template match='item[@sku]'><xsl:call-template name='price'><xsl:with-param name='net' select='.'/>
           </xsl:call-template></xsl:template>
         <xsl:template name='price'><xsl:param name='net'/><xsl:variable name='gross' select='$net * 1.19'/>
           <xsl:choose><xsl:when test='$gross &gt; 100'><high><xsl:value-of select='$gross'/></high></xsl:when>
           <xsl:when test='$gross &gt; 10'><mid><xsl:value-of select='$gross'/></mid></xsl:when>
           <xsl:otherwise><low/></xsl:otherwise></xsl:choose></xsl:template>
         <xsl:template match='note'/><xsl:template match='address'/><xsl:template match='order/phone'/>",
    ),
    (
        "keys",
        "1.0",
        "<xsl:output method='text'/><xsl:key name='c' match='order' use='customer'/><xsl:template match='/'>
         <xsl:for-each select=\"orders/order[generate-id() = generate-id(key('c', customer)[1])]\">
         <xsl:sort select='customer'/><xsl:value-of select=\"concat(customer, sum(key('c', customer)/item))\"/>
         </xsl:for-each></xsl:template>",
    ),
    (
        "recursion",
        "1.0",
        "<xsl:output method='text'/>
         <xsl:template match='/'><xsl:for-each select='orders/order[position() &lt; 1000]'>
           <xsl:call-template name='pad'><xsl:with-param name='text' select='@id'/></xsl:call-template></xsl:for-each>
         </xsl:template>
         <xsl:template name='pad'><xsl:param name='text'/><xsl:choose>
           <xsl:when test='string-length($text) &lt; 40'><xsl:call-template name='pad'>
             <xsl:with-param name='text' select=\"concat('0', $text)\"/></xsl:call-template></xsl:when>
           <xsl:otherwise><xsl:value-of select='$text'/></xsl:otherwise></xsl:choose></xsl:template>",
    ),
    (
        "functions",
        "2.0",
        "<xsl:output method='text'/>
         <xsl:function name='my:fib' as='xs:integer'><xsl:param name='n' as='xs:integer'/>
           <xsl:sequence select='if ($n lt 2) then $n else my:fib($n - 1) + my:fib($n - 2)'/></xsl:function>
         <xsl:template match='/'><xsl:value-of select='my:fib(20)'/></xsl:template>",
    ),
    (
        "strings",
        "2.0",
        "<xsl:output method='text'/>
         <xsl:template match='/'><xsl:for-each select='orders/order'>
           <xsl:variable name='parts' select=\"tokenize(customer, ' ')\"/>
           <xsl:value-of select=\"string-join((upper-case($parts[1]), replace($parts[2], '[0-5]', 'x'),
              substring-after(@id, 'o')), '-')\"/></xsl:for-each></xsl:template>",
    ),
    (
        "groups",
        "2.0",
        "<xsl:template match='/'><customers><xsl:for-each-group select='orders/order' group-by='customer'>
           <xsl:sort select='current-grouping-key()'/><customer name='{current-grouping-key()}'
             sum='{sum(current-group()/item)}'><xsl:for-each select='current-group()[@day = 1]'><first id='{@id}'/>
           </xsl:for-each></customer></xsl:for-each-group></customers></xsl:template>",
    ),
];

fn text(version: &str, body: &str) -> String {
    format!(
        "<xsl:stylesheet version='{version}' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:my='urn:my'
           xmlns:xs='http://www.w3.org/2001/XMLSchema' exclude-result-prefixes='my xs'>{body}</xsl:stylesheet>"
    )
}

/// Measures those whose name is `only`, or all.
pub fn run(only: Option<&str>, budget: Duration) -> Result<(), Error> {
    let xml = super::orders(20_000);
    println!("\nstylesheets for 20,000 orders, parsed before, with serialization");
    let source = Document::parse(&xml)?;
    for (name, version, body) in SHEETS {
        if only.is_some_and(|only| only != name) {
            continue;
        }
        let sheet = Stylesheet::parse(&text(version, body))?;
        let run = Transformation::new(&sheet).source(source.root()).text_results(true);
        run.run().into_result()?;
        super::bench(name, budget, || {
            black_box(run.run().into_result().and_then(|results| results.principal().serialize()).ok());
        });
    }
    Ok(())
}

/// Writes the workload as files, for other processors.
pub fn write(folder: &std::path::Path) -> std::io::Result<()> {
    std::fs::write(folder.join("orders.xml"), super::orders(20_000))?;
    for (name, version, body) in SHEETS {
        std::fs::write(folder.join(format!("{name}.xsl")), text(version, body))?;
    }
    Ok(())
}
