# A C extension that renders Markdown.
require "redcarpet"
puts Redcarpet::Markdown.new(Redcarpet::Render::HTML).render("*x*")
__END__
<p><em>x</em></p>
