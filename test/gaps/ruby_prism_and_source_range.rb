# ruby 4.1 names the parser that compiled the program `Ruby::Prism`, and a
# method, a proc and a backtrace location answer where they were written.
p Ruby.constants.sort - %i[Box]
p defined?(Ruby::Prism), Ruby::SourceRange.class
def m = caller_locations(0, 1).first
loc = m
p loc.respond_to?(:source_range), loc.respond_to?(:syntax_tree)
[loc, method(:m), proc { 1 }].each do |at|
  puts at.source_range.inspect.sub(/ \S+\.rb/, " FILE")
end
__END__
[:COPYRIGHT, :DESCRIPTION, :ENGINE, :ENGINE_VERSION, :PATCHLEVEL, :PLATFORM, :Prism, :RELEASE_DATE, :REVISION, :SourceRange, :VERSION]
"constant"
Class
true
true
#<Ruby::SourceRange FILE:(5,8)-(5,30)>
#<Ruby::SourceRange FILE:(5,0)-(5,36)>
#<Ruby::SourceRange FILE:(8,23)-(8,28)>
