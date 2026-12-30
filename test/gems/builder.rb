# XML through `method_missing` on a BasicObject.
require "builder"
puts(Builder::XmlMarkup.new.a { |x| x.b 1 })
__END__
<a><b>1</b></a>
