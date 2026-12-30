# A template with a loop.
require "liquid"
puts Liquid::Template.parse("{% for i in (1..3) %}{{i}}{% endfor %}").render
__END__
123
