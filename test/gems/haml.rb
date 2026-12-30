# A template.
require "haml"
puts Haml::Template.new { "%p= 1+1" }.render
__END__
<p>2</p>
