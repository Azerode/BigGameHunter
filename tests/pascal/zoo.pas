program zoo;

{$mode objfpc}{$H+}

uses sysutils;

type
  TAnimal = class
  private
    fname: string;
    fage: longint;
  protected
    function sound: string; virtual; abstract;
  public
    constructor create(const called: string; age: longint);
    procedure speak; virtual;
    function legs: longint; virtual;
    property name: string read fname;
  end;

  TTricks = class
    names: array of string;
    procedure add(const trick: string); virtual;
  end;

  TDog = class(TAnimal)
  private
    ftricks: TTricks;
  protected
    function sound: string; override;
  public
    constructor create(const called: string; age: longint);
    destructor destroy; override;
    procedure learn(const trick: string); virtual;
    procedure speak; override;
  end;

  TBird = class(TAnimal)
  protected
    function sound: string; override;
  public
    function legs: longint; override;
  end;

constructor TAnimal.create(const called: string; age: longint);
begin
  fname := called;
  fage := age;
end;

procedure TAnimal.speak;
begin
  writeln(fname, ' says ', sound);
end;

function TAnimal.legs: longint;
begin
  legs := 4;
end;

procedure TTricks.add(const trick: string);
begin
  setlength(names, length(names) + 1);
  names[high(names)] := trick;
end;

constructor TDog.create(const called: string; age: longint);
begin
  inherited create(called, age);
  ftricks := TTricks.create;
end;

destructor TDog.destroy;
begin
  ftricks.free;
  inherited destroy;
end;

function TDog.sound: string;
begin
  sound := 'woof';
end;

procedure TDog.learn(const trick: string);
begin
  ftricks.add(trick);
end;

procedure TDog.speak;
var
  i: longint;
begin
  inherited speak;
  for i := 0 to high(ftricks.names) do
    writeln('  knows ', ftricks.names[i]);
end;

function TBird.sound: string;
begin
  sound := 'tweet';
end;

function TBird.legs: longint;
begin
  legs := 2;
end;

function count(const all: array of TAnimal): longint;
var
  i: longint;
begin
  count := 0;
  for i := 0 to high(all) do
    count := count + all[i].legs;
end;

var
  dog: TDog;
  all: array[0..1] of TAnimal;
  i: longint;
begin
  dog := TDog.create('Rex', paramcount + 3);
  dog.learn('sit');
  dog.learn('roll');
  all[0] := dog;
  all[1] := TBird.create('Tweety', 1);
  for i := 0 to 1 do
    all[i].speak;
  writeln(count(all), ' legs');
  if all[1] is TBird then
    writeln('a bird');
  for i := 0 to 1 do
    all[i].free;
end.
