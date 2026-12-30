# A section over an array.
require "mustache"
puts Mustache.render("{{#a}}{{b}}{{/a}}", a: [{ b: 1 }, { b: 2 }])
__END__
12
