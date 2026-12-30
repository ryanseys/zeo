# A URI template.
require "addressable/template"
p Addressable::Template.new("http://a/{x}").expand(x: 1).to_s
__END__
"http://a/1"
