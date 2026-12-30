# Markdown to HTML.
require "kramdown"
puts Kramdown::Document.new("# hi\n\n*x*").to_html
__END__
<h1 id="hi">hi</h1>

<p><em>x</em></p>
