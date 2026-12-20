<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt3">
  <pattern>
    <rule context="order">
      <assert test="count(line) lt $limit">There are too many lines.</assert>
    </rule>
  </pattern>
</schema>
