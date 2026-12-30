# A module may prepend another and still define methods of its own. Its includers
# find the prepended module first, then the module, then what it includes.
module Base
  def name = "base"
  def plain = "plain"
end

module Fetch
  def name = "fetch(#{super})"
  def helper = "fetch helper, #{super}"

  private

  def secret = "fetch secret"
end

module Match
  include Base
  prepend Fetch

  def name = "match(#{super})"
  def only_here(x) = "#{x}: #{name}, #{plain}, #{secret}"

  protected

  def helper = "match helper"

  private

  def secret = "match secret"
end

class Plain
  include Match

  def name = "plain(#{super})"
end

class Text < String
  include Match
end

class Failure < StandardError
  include Match
end

[Plain.new, Text.new("t"), Failure.new].each do |object|
  p object.name, object.only_here(1), object.helper
  begin
    object.secret
  rescue NoMethodError => e
    puts e.message[/\A.*? called/]
  end
end

p Plain.ancestors.take(4)
p Match.instance_methods(false).sort, Match.private_instance_methods(false)
p Match.instance_method(:name).owner, Match.instance_method(:only_here).owner
p Plain.instance_method(:name).super_method.owner
p Plain.new.method(:name).super_method.super_method.call

module Match
  def only_here(x) = "reopened #{x}"
  def name = "again(#{super})"
end
p Plain.new.only_here(2), Text.new("t").name
__END__
"plain(fetch(match(base)))"
"1: plain(fetch(match(base))), plain, fetch secret"
"fetch helper, match helper"
private method 'secret' called
"fetch(match(base))"
"1: fetch(match(base)), plain, fetch secret"
"fetch helper, match helper"
private method 'secret' called
"fetch(match(base))"
"1: fetch(match(base)), plain, fetch secret"
"fetch helper, match helper"
private method 'secret' called
[Plain, Fetch, Match, Base]
[:helper, :name, :only_here]
[:secret]
Fetch
Match
Fetch
"match(base)"
"reopened 2"
"fetch(again(base))"
