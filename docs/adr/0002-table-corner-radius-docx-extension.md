# Table corner radius is saved in a .docx extension that Word ignores

Word has no corner radius for tables, and WordprocessingML has no element for one. WordCraft keeps the
table corner radius in a .docx by writing it inside the table's properties in a WordCraft namespace that
the file lists as ignorable (Markup Compatibility, `mc:Ignorable`). Word and other readers open the file
and lay the table out with square corners; WordCraft reads the radius back. When Word saves the file again
it drops the unknown markup, so the radius is lost after a round trip through Word. HTML export writes CSS
`border-radius` with the radius WordCraft draws (the request, scaled down by the CSS rule where two
corners on one edge would overlap; rows don't limit it, since WordCraft keeps every cell's text clear of
the curves, though a browser doesn't); ODT, RTF and Markdown have no equivalent, so their export drops it and the save reports
the loss.

## Considered options

- **Drop it from .docx**: the main format would lose the feature on every save, so it would be useless.
- **A `customXml` part keyed to tables**: survives Word's save more often, but needs stable table ids
  that Word does not keep either, and splits one table's formatting across two parts.
- **Draw the table as a rounded shape behind it**: Word would show the corners, but the shape is not
  the table, moves independently, and breaks editing and pagination.
