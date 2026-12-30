# A template.
require "slim"
puts Slim::Template.new { "p = 1+1" }.render
__END__
<p>2</p>
