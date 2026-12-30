# A frame of a singleton `def` carries the method's name, on `main` as anywhere.
def self.on_main = raise("main")
def self.with_block = [1].each { raise "in a block" }

if ENV.key?("PATH")
  def self.guarded = raise("guarded")
end

o = Object.new
def o.on_object = raise("object")

def label
  yield
rescue => e
  puts e.message
  puts e.backtrace.first(3).map { _1[/in .*/] }
end

label { on_main }
label { with_block }
label { guarded }
label { o.on_object }

def self.name_of_me = __method__
p name_of_me
def self.where = caller_locations(0, 1).first.base_label
p where

# A guard only the run time answers does not make it one of Object's.
$t = true
if $t
  def self.g1 = 1
end
p((g1 rescue $!.message))
if $t
  def g2 = 2
end
p((g2 rescue $!.message))
if $t
  puts "ran"
  def self.g3 = 3
end
p((g3 rescue $!.message))
begin
  def self.g4 = 4
end
p((g4 rescue $!.message))
[1].each { def self.g5 = 5 }
p((g5 rescue $!.message))
__END__
main
in 'on_main'
in 'block in <main>'
in 'Object#label'
in a block
in 'block in with_block'
in 'Array#each'
in 'with_block'
guarded
in 'guarded'
in 'block in <main>'
in 'Object#label'
object
in 'on_object'
in 'block in <main>'
in 'Object#label'
:name_of_me
"where"
1
2
ran
3
4
5
